//! work.feed updates use a paused previous scope as the rollback snapshot.
use super::*;
use rusqlite::OptionalExtension;

struct Candidate {
    digest: String,
    id: String,
    old: String,
    scope: String,
    epoch: String,
    owner: String,
    snapshot: (Option<String>, i64),
    retries: u8,
}
impl Candidate {
    fn stamp(&self, db: &Connection) -> Result<(Option<String>, i64)> {
        Ok(db.query_row("SELECT cursor,coalesce(generation,0) FROM scopes JOIN packages USING(id) LEFT JOIN feed_sequence USING(s)
            WHERE s=? AND id=? AND epoch=? AND owner=? AND digest=? AND enabled AND NOT paused
            AND s NOT IN (SELECT s FROM feed_health WHERE stopped)",params![self.scope,self.id,self.epoch,self.owner,self.old],|r|Ok((r.get(0)?,r.get(1)?)))?)
    }
    fn probe(mut self, path: &Path) -> Result<Self> {
        let mut isolated = Connection::open_in_memory()?;
        data::init(&isolated)?;
        {
            // Capture one read snapshot, then release all store locks before spawning the provider.
            let mut db = data::open(path)?;
            let read = db.transaction()?;
            self.snapshot = self.stamp(&read)?;
            let target = isolated.transaction()?;
            target.execute(
                "INSERT INTO packages VALUES(?,?,1)",
                [&self.id, &self.digest],
            )?;
            target.execute(
                "INSERT INTO scopes(s,id,epoch,paused,cursor) VALUES(?,?,?,0,?)",
                params![self.scope, self.id, self.epoch, self.snapshot.0],
            )?;
            {
                let mut query =
                    read.prepare("SELECT s,k,rev,body,state,ready FROM facts WHERE s=?")?;
                let mut rows = query.query([&self.scope])?;
                let mut insert = target
                    .prepare("INSERT INTO facts(s,k,rev,body,state,ready) VALUES(?,?,?,?,?,?)")?;
                while let Some(row) = rows.next()? {
                    insert.execute(params![
                        row.get_ref(0)?,
                        row.get_ref(1)?,
                        row.get_ref(2)?,
                        row.get_ref(3)?,
                        row.get_ref(4)?,
                        row.get_ref(5)?
                    ])?;
                }
            }
            target.commit()?;
        }
        let mut probe = || -> Result<()> {
            let staged = pkg::installed(path, &self.id, &self.digest)?;
            let mut cmd = staged.command();
            cmd.arg("--stdio");
            let mut rpc = Process::isolated(cmd, &staged.m, true, Arc::default())?;
            let cursor = self.snapshot.0.as_deref();
            let v = pages::external(&staged.m, cursor, |request| rpc.call(request))?;
            data::apply_pages(&mut isolated, &self.scope, &self.epoch, cursor, v)
        };
        if let Err(e) = probe() {
            if e.is::<data::RevisionConflict>()
                || matches!(
                    e.downcast_ref::<crate::bridge::Fault>(),
                    Some(crate::bridge::Fault::Protocol(_))
                )
            {
                let mut db = data::open(path)?;
                let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if self.stamp(&tx)? == self.snapshot {
                    tx.execute(
                        "UPDATE feed_files SET bad=1 WHERE id=? AND digest=?",
                        [&self.id, &self.digest],
                    )?;
                    tx.commit()?;
                }
            }
            return Err(e);
        }
        Ok(self)
    }
}
pub(super) struct Update(thread::JoinHandle<Result<Candidate>>);
#[cfg(test)]
impl Update {
    pub(super) fn finished(&self) -> bool {
        self.0.is_finished()
    }
}
fn number(p: &Package) -> Result<Vec<u32>> {
    Ok(p.m["version"]
        .as_str()
        .context("缺少版本")?
        .split('.')
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?)
}
impl Hub {
    // Bundled components are pinned to the current host build. A previous
    // installation can be refreshed without uninstalling user grants or cards.
    pub(super) fn replace_bundled(&mut self, p: &Package) -> Result<()> {
        ensure!(
            matches!(p.id.as_str(), "source.codex" | "source.studio")
                && p.m["permissions"] != json!([])
        );
        let id = &p.id;
        let old: String =
            self.db
                .query_row("SELECT digest FROM packages WHERE id=?", [id], |r| r.get(0))?;
        ensure!(old != p.digest, "内置组件已与当前宿主一致");
        let base = self.path.parent().unwrap();
        let dest = pkg::dir(base, &p.digest)?;
        if !dest.try_exists()? {
            let tmp = base.join(token()?);
            p.stage(&tmp)?;
            fs::rename(tmp, dest)?;
        }
        let _verified = pkg::installed(&self.path, id, &p.digest)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let keys = tx
            .prepare("SELECT s FROM scopes WHERE id=?")?
            .query_map([id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for s in &keys {
            ensure!(
                tx.execute(
                    "UPDATE scopes SET epoch=?,stale=1 WHERE owner=? AND s=?",
                    [&token()?, &self.owner, s]
                )? == 1
            );
            tx.execute("DELETE FROM feed_watermarks WHERE s=?", [s])?;
        }
        ensure!(
            tx.execute(
                "UPDATE packages SET digest=? WHERE id=? AND digest=?",
                [&p.digest, id, &old]
            )? == 1
        );
        tx.execute(
            "INSERT OR IGNORE INTO feed_files(id,digest) VALUES(?,?)",
            [id, &p.digest],
        )?;
        tx.commit()?;
        for s in keys {
            self.workers.remove(&s);
        }
        self.version_note = "已更新内置来源。旧版项目 Hook 请移除并重新配置。".into();
        self.refresh()
    }
    pub(super) fn upgrade(&mut self, p: Package) -> Result<()> {
        ensure!(
            self.upgrade.is_none()
                && p.m["permissions"] == json!([])
                && p.m["collector_input"] != true
                && !self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM feed_channels WHERE id=?)",
                    [&p.id],
                    |r| r.get::<_, bool>(0)
                )?,
            "仅支持无额外权限的第三方来源"
        );
        let (old,s,e):(String,String,String)=self.db.query_row(
          "SELECT digest,s,epoch FROM packages JOIN scopes USING(id) WHERE id=? AND owner=? AND enabled AND NOT paused AND s NOT IN (SELECT s FROM feed_health WHERE stopped)",
          [&p.id,&self.owner],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let prev = pkg::installed(&self.path, &p.id, &old)?;
        ensure!(number(&p)? > number(&prev)?, "升级版本必须递增");
        ensure!(
            !self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM feed_files WHERE digest=? AND bad)",
                [&p.digest],
                |r| r.get::<_, bool>(0)
            )?,
            "候选已隔离"
        );
        let owner = self.owner.clone();
        let path = self.path.clone();
        let digest = p.digest.clone();
        let id = p.id.clone();
        self.db.execute(
            "INSERT OR IGNORE INTO feed_files(id,digest) VALUES(?,?)",
            [&id, &digest],
        )?;
        self.version_note = "正在后台验证工作来源".into();
        self.upgrade = Some(Update(thread::spawn(move || {
            let base = path.parent().unwrap();
            let dest = pkg::dir(base, &digest)?;
            if !dest.try_exists()? {
                let tmp = base.join(token()?);
                p.stage(&tmp)?;
                fs::rename(tmp, &dest)?;
            }
            Candidate {
                digest,
                id,
                old,
                scope: s,
                epoch: e,
                owner,
                snapshot: (None, 0),
                retries: 0,
            }
            .probe(&path)
        })));
        Ok(())
    }
    fn complete_upgrade(&mut self, mut c: Candidate) -> Result<bool> {
        let _verified = pkg::installed(&self.path, &c.id, &c.digest)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(c.owner == self.owner);
        if c.stamp(&tx)? != c.snapshot {
            drop(tx);
            ensure!(c.retries < 3, "来源持续更新，请稍后重试");
            c.retries += 1;
            let path = self.path.clone();
            self.upgrade = Some(Update(thread::spawn(move || c.probe(&path))));
            return Ok(false);
        }
        let Candidate {
            digest,
            id,
            old,
            scope: s,
            epoch,
            ..
        } = c;
        let next = token()?;
        ensure!(
            tx.execute(
                "UPDATE packages SET digest=? WHERE id=? AND digest=? AND enabled",
                [&digest, &id, &old]
            )? == 1
        );
        tx.execute(
            "DELETE FROM scopes WHERE s IN (SELECT archived FROM feed_prior WHERE id=?)",
            [&id],
        )?;
        ensure!(
            tx.execute(
                "UPDATE scopes SET paused=1,epoch=?,stale=1 WHERE s=? AND epoch=? AND NOT paused",
                [&token()?, &s, &epoch]
            )? == 1
        );
        tx.execute("INSERT INTO scopes(s,id,epoch,paused,root,identity,owner,cursor) SELECT ?,id,?,0,root,identity,owner,cursor FROM scopes WHERE s=?",[&next,&token()?,&s])?;
        tx.execute("INSERT INTO facts SELECT ?,k,rev,state,body,title,step,local,manual,snooze,ready,changed FROM facts WHERE s=?",[&next,&s])?;
        tx.execute(
            "INSERT INTO notices SELECT ?,k,ready,kind,pending FROM notices WHERE s=?",
            [&next, &s],
        )?;
        tx.execute(
            "INSERT INTO feed_health SELECT ?,reason,stopped,gap FROM feed_health WHERE s=?",
            [&next, &s],
        )?;
        tx.execute("INSERT INTO feed_replay SELECT ?,k,rev,ready,pending,snooze FROM feed_replay WHERE s=?",[&next,&s])?;
        tx.execute("UPDATE notices SET pending=0 WHERE s=?", [&s])?;
        tx.execute(
            "INSERT INTO feed_prior(id,archived,digest) VALUES(?,?,?)",
            [&id, &s, &old],
        )?;
        tx.commit()?;
        self.refresh()?;
        Ok(true)
    }
    pub(super) fn restore(&mut self, id: &str, auto: bool) -> Result<()> {
        let (old, s): (String, String) = self.db.query_row(
            "SELECT digest,archived FROM feed_prior WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let _old = pkg::installed(&self.path, id, &old)?;
        // Acquire the writer before reading live facts. The worker can otherwise
        // advance the cursor and invalidate a deferred read-to-write upgrade.
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if auto {
            tx.execute(
                "UPDATE feed_files SET bad=1 WHERE digest=(SELECT digest FROM packages WHERE id=?)",
                [id],
            )?;
        }
        // Only identical facts can receive newer local decisions automatically.
        // Keep divergent edits private to this installation and owner for review.
        let live: String = tx.query_row(
            "SELECT s FROM scopes WHERE id=? AND s<>? AND owner=?",
            params![id, s, self.owner],
            |r| r.get(0),
        )?;
        let conflicts=tx.execute("INSERT INTO feed_conflicts(id,owner,k,rev,title,manual,local,snooze)
            SELECT ?1,?2,n.k,n.rev,n.title,n.manual,n.local,n.snooze FROM facts n LEFT JOIN facts o ON o.s=?3 AND o.k=n.k
            WHERE n.s=?4 AND (o.body IS NOT n.body OR o.ready IS NOT n.ready OR o.state IS NOT n.state)
            AND (n.manual IS NOT o.manual OR n.local<>coalesce(o.local,'') OR n.snooze<>coalesce(o.snooze,0))",
            params![id,self.owner,s,live])?;
        tx.execute("UPDATE facts AS o SET manual=n.manual,local=n.local,snooze=n.snooze
            FROM facts AS n WHERE o.s=? AND n.s=? AND o.k=n.k AND o.body=n.body AND o.ready=n.ready AND o.state=n.state",[&s,&live])?;
        // Delivery belongs to a ready generation, not the exact wording used by a release.
        tx.execute("DELETE FROM feed_replay WHERE s=?", [&s])?;
        tx.execute("INSERT INTO feed_replay SELECT ?1,f.k,f.rev,f.ready,
            coalesce(n.pending,0) AND f.local='' AND f.state='actionable',f.snooze
            FROM facts f LEFT JOIN notices n ON n.s=f.s AND n.k=f.k AND n.ready=f.ready AND n.kind='ready'
            WHERE f.s=?2 AND f.ready>0", [&s,&live])?;
        tx.execute("INSERT OR REPLACE INTO feed_replay SELECT ?,k,rev,ready,pending,snooze FROM feed_replay WHERE s=?",[&s,&live])?;
        // Keep the original queue slot visible to diagnostics while stale.
        // take() excludes both stale scopes and unresolved replay guards.
        tx.execute("INSERT INTO notices(s,k,ready,kind,pending)
            SELECT r.s,r.k,r.ready,'ready',r.pending FROM feed_replay r JOIN facts f USING(s,k,ready)
            WHERE r.s=? AND f.state='actionable' AND (r.pending OR EXISTS
                (SELECT 1 FROM notices n WHERE n.s=r.s AND n.k=r.k AND n.ready=r.ready AND n.kind='ready'))
            ON CONFLICT(s,k,ready,kind) DO UPDATE SET pending=excluded.pending",[&s])?;
        tx.execute("UPDATE packages SET digest=? WHERE id=?", [&old, id])?;
        tx.execute("DELETE FROM scopes WHERE id=? AND s<>?", [id, &s])?;
        tx.execute("DELETE FROM feed_prior WHERE id=?", [id])?;
        tx.execute(
            "UPDATE scopes SET epoch=?,stale=1,paused=0 WHERE s=?",
            [&token()?, &s],
        )?;
        tx.commit()?;
        self.version_note = if auto {
            "新版本连续失败，已隔离并恢复上一版"
        } else {
            "已恢复上一版、卡片和游标"
        }
        .into();
        if conflicts > 0 {
            self.version_note
                .push_str(&format!(" · {conflicts} 项人工修改待核对"));
        }
        self.refresh()
    }
    pub(super) fn maintain(&mut self) -> Result<()> {
        if self.upgrade.as_ref().is_some_and(|j| j.0.is_finished()) {
            let result = self
                .upgrade
                .take()
                .unwrap()
                .0
                .join()
                .map_err(|_| anyhow::anyhow!("验证线程异常"))?;
            self.version_note = match result.and_then(|c| self.complete_upgrade(c)) {
                Ok(true) => "来源已升级，可从服务菜单回退".into(),
                Ok(false) => "来源游标或事实已变化，正在重新验证".into(),
                Err(e) if e.is::<data::RevisionConflict>() => {
                    "升级拒绝，同一修订内容冲突，已保留原版本".into()
                }
                Err(_) => "升级失败，已保留原版本。请核对包与游标兼容性。".into(),
            }
        }
        let bad:Option<String>=self.db.query_row("SELECT id FROM feed_prior JOIN packages USING(id) WHERE enabled AND failures>=3 LIMIT 1",[],|r|r.get(0)).optional()?;
        if let Some(id) = bad {
            self.restore(&id, true)?;
        }
        Ok(())
    }
}

//! work.feed updates use a paused previous scope as the rollback snapshot.
use super::*;
use anyhow::bail;
use rusqlite::OptionalExtension;

struct Candidate {
    digest: String,
    id: String,
    old: String,
    scope: String,
    epoch: String,
}
pub(super) struct Update(thread::JoinHandle<Result<Candidate>>);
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
            self.upgrade.is_none() && p.m["permissions"] == json!([]),
            "仅支持无额外权限的第三方来源"
        );
        let (old,s,e,cursor):(String,String,String,Option<String>)=self.db.query_row(
          "SELECT digest,s,epoch,cursor FROM packages JOIN scopes USING(id) WHERE id=? AND owner=? AND enabled AND NOT paused AND s NOT IN (SELECT s FROM feed_health WHERE stopped)",
          [&p.id,&self.owner],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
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
            let probe = || -> Result<()> {
                let staged = pkg::installed(&path, &id, &digest)?;
                let mut cmd = staged.command();
                cmd.arg("--stdio");
                let mut rpc = Process::isolated(cmd, &staged.m, true, Arc::default())?;
                let mut isolated = Connection::open_in_memory()?;
                data::init(&isolated)?;
                isolated.execute("INSERT INTO packages VALUES(?,?,1)", [&id, &digest])?;
                isolated.execute(
                    "INSERT INTO scopes(s,id,epoch,paused,cursor) VALUES(?,?,?,0,?)",
                    params![s, id, e, cursor],
                )?;
                let v = pages::external(&staged.m, cursor.as_deref(), |request| rpc.call(request))?;
                data::apply_pages(&mut isolated, &s, &e, cursor.as_deref(), v)
            };
            if let Err(e) = probe() {
                if !matches!(
                    e.downcast_ref::<crate::bridge::Fault>(),
                    Some(crate::bridge::Fault::Protocol(_))
                ) {
                    return Err(e.context("候选暂未通过探测，保留当前版本"));
                }
                data::open(&path)?
                    .execute("UPDATE feed_files SET bad=1 WHERE digest=?", [&digest])?;
                bail!("候选握手或游标探测失败，已隔离")
            }
            Ok(Candidate {
                digest,
                id,
                old,
                scope: s,
                epoch: e,
            })
        })));
        Ok(())
    }
    fn complete_upgrade(&mut self, c: Candidate) -> Result<()> {
        let Candidate {
            digest,
            id,
            old,
            scope: s,
            epoch,
        } = c;
        let _verified = pkg::installed(&self.path, &id, &digest)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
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
        tx.execute("UPDATE notices SET pending=0 WHERE s=?", [&s])?;
        tx.execute(
            "INSERT INTO feed_prior(id,archived,digest) VALUES(?,?,?)",
            [&id, &s, &old],
        )?;
        tx.commit()?;
        self.refresh()
    }
    pub(super) fn restore(&mut self, id: &str, auto: bool) -> Result<()> {
        let (old, s): (String, String) = self.db.query_row(
            "SELECT digest,archived FROM feed_prior WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let _old = pkg::installed(&self.path, id, &old)?;
        let tx = self.db.transaction()?;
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
        let conflicts=tx.execute("INSERT INTO feed_conflicts
            SELECT ?1,?2,n.k,n.rev,n.title,n.manual,n.local,n.snooze FROM facts n LEFT JOIN facts o ON o.s=?3 AND o.k=n.k
            WHERE n.s=?4 AND (o.body IS NOT n.body OR o.ready IS NOT n.ready OR o.state IS NOT n.state)
            AND (n.manual IS NOT o.manual OR n.local<>coalesce(o.local,'') OR n.snooze<>coalesce(o.snooze,0))",
            params![id,self.owner,s,live])?;
        tx.execute("UPDATE facts AS o SET manual=n.manual,local=n.local,snooze=n.snooze
            FROM facts AS n WHERE o.s=? AND n.s=? AND o.k=n.k AND o.body=n.body AND o.ready=n.ready AND o.state=n.state",[&s,&live])?;
        tx.execute("UPDATE notices AS o SET pending=EXISTS(
            SELECT 1 FROM notices n JOIN facts f USING(s,k,ready) JOIN facts prior ON prior.s=o.s AND prior.k=o.k
            WHERE n.s=?1 AND n.k=o.k AND n.ready=o.ready AND n.kind=o.kind AND n.pending AND f.body=prior.body AND f.state=prior.state AND f.local='')
            WHERE o.s=?2",[&live,&s])?;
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
                Ok(()) => "来源已升级，可从服务菜单回退".into(),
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

use crate::{
    bridge::{Process, token},
    feed_db as data,
    feed_package::{self as pkg, Package},
    feed_scope as scope, pipe,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::json;
use std::{
    collections::HashMap,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[path = "feed_collector.rs"]
mod collector;
pub(crate) use collector::import;
#[path = "feed_ingest.rs"]
mod ingest;
#[path = "feed_hooks.rs"]
mod local;
#[path = "feed_menu.rs"]
mod menu;
#[path = "feed_pages.rs"]
mod pages;
#[path = "feed_versions.rs"]
mod versions;

struct Worker {
    cancel: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.thread.thread().unpark();
    }
}
#[derive(Clone)]
struct Job {
    s: String,
    id: String,
    epoch: String,
    digest: String,
}
impl Job {
    fn failed(&self, db: &mut Connection, e: &anyhow::Error) -> Result<bool> {
        use crate::bridge::Fault;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE scopes SET stale=1 WHERE s=? AND epoch=? AND NOT paused AND id IN (SELECT id FROM packages WHERE id=? AND enabled AND digest=?)",
            [&self.s,&self.epoch,&self.id,&self.digest])? != 1 {return Ok(false)}
        let resetting: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM feed_health WHERE s=? AND stopped)",
            [&self.s],
            |r| r.get(0),
        )?;
        let fault = e.downcast_ref::<Fault>();
        let (reason, stop) = match fault {
            _ if e.is::<data::RevisionConflict>() => {
                ("同一修订内容冲突，已暂停。请回退或核实后重新启用", true)
            }
            Some(Fault::Rpc(-32001, _)) => ("未授权，核实后请重新启用", true),
            Some(Fault::Rpc(-32003, _)) => ("游标失效，请重新启用并核实历史", true),
            _ if resetting => ("重建基线失败，请核实授权后重新启用", true),
            Some(Fault::Rpc(-32002, _)) => ("临时离线，稍后自动重试", false),
            Some(Fault::Protocol(_) | Fault::Exited) => ("来源程序或协议异常", false),
            _ => ("同步中断，稍后自动重试", false),
        };
        tx.execute("INSERT INTO feed_health(s,reason,stopped) VALUES(?,?,?) ON CONFLICT(s) DO UPDATE SET reason=excluded.reason,stopped=excluded.stopped",params![self.s,reason,stop])?;
        let attributable = matches!(fault, Some(Fault::Protocol(_) | Fault::Exited)) && !stop;
        tx.execute(
            "UPDATE feed_prior SET failures=CASE WHEN ? THEN failures+1 ELSE 0 END WHERE id=?",
            params![attributable, self.id],
        )?;
        tx.commit()?;
        Ok(!stop)
    }
    fn sync(
        &self,
        db: &mut Connection,
        owner: &str,
        mut poll: impl FnMut(&Connection, Option<&str>) -> Result<Vec<serde_json::Value>>,
    ) -> Result<()> {
        let s = &self.s;
        scope::grant(db, s, &self.epoch, &self.id)?;
        let mut cursor:Option<String>=db.query_row("SELECT cursor FROM scopes WHERE s=? AND epoch=? AND owner=? AND s NOT IN (SELECT s FROM feed_health WHERE stopped)",[s,&self.epoch,owner],|r|r.get(0))?;
        let result = match poll(db, cursor.as_deref()) {
            Err(e)
                if cursor.is_some()
                    && matches!(
                        e.downcast_ref::<crate::bridge::Fault>(),
                        Some(crate::bridge::Fault::Rpc(-32003, _))
                    ) =>
            {
                // Persist the attempt before calling out. A crash cannot start a reset loop.
                let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                scope::grant(&tx, s, &self.epoch, &self.id)?;
                ensure!(tx.execute("UPDATE scopes SET cursor=NULL,stale=1 WHERE s=? AND epoch=? AND owner=? AND cursor=? AND s NOT IN (SELECT s FROM feed_health WHERE gap)",params![s,self.epoch,owner,cursor])?==1,e);
                tx.execute("INSERT INTO feed_health(s,reason,stopped,gap) VALUES(?,'基线重建中或中断，历史可能缺失',1,1) ON CONFLICT(s) DO UPDATE SET gap=1,stopped=1,reason=excluded.reason",[s])?;
                tx.commit()?;
                cursor = None;
                poll(db, None)?
            }
            other => other?,
        };
        scope::grant(db, s, &self.epoch, &self.id)?;
        data::apply_pages(db, s, &self.epoch, cursor.as_deref(), result)
    }
    fn run(&self, path: &Path, cancel: &Arc<AtomicBool>, delay: &mut u64) -> Result<()> {
        let mut db = data::open(path)?;
        let s = &self.s;
        scope::grant(&db, s, &self.epoch, &self.id)?;
        let owner = pipe::sid()?;
        let p = pkg::installed(path, &self.id, &self.digest)?;
        let mut cmd = p.command();
        cmd.arg("--stdio");
        let mut rpc = Process::isolated(cmd, &p.m, false, cancel.clone())?;
        while !cancel.load(Ordering::Acquire) {
            self.sync(&mut db, &owner, |db, cursor| {
                pages::fetch(db, self, &p.m, cursor, |request| {
                    scope::grant(db, s, &self.epoch, &self.id)?;
                    let v = rpc.call(request)?;
                    ensure!(!cancel.load(Ordering::Acquire));
                    Ok(v)
                })
            })?;
            *delay = 5;
            thread::park_timeout(Duration::from_millis(
                if self.id == "source.codex" || self.id == "source.studio" {
                    300
                } else {
                    1200
                },
            ));
        }
        Ok(())
    }
    fn spawn(self, path: PathBuf) -> Worker {
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let thread = thread::spawn(move || {
            let mut delay = 5;
            while !stop.load(Ordering::Acquire) {
                let Err(e) = self.run(&path, &stop, &mut delay) else {
                    break;
                };
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(mut db) = data::open(&path)
                    && matches!(self.failed(&mut db, &e), Ok(false))
                {
                    break;
                }
                thread::park_timeout(Duration::from_secs(delay));
                if !matches!(
                    e.downcast_ref::<crate::bridge::Fault>(),
                    Some(crate::bridge::Fault::Protocol(_) | crate::bridge::Fault::Exited)
                ) {
                    delay = (delay * 2).min(300);
                }
            }
        });
        Worker { cancel, thread }
    }
}
pub struct Hub {
    path: PathBuf,
    db: Connection,
    workers: HashMap<String, Worker>,
    owner: String,
    _lock: File,
    studio: HashMap<String, String>,
    studio_key: Option<String>,
    tick: Instant,
    pub editing: bool,
    actions: Vec<menu::Action>,
    view: menu::View,
    conflicts: (bool, i64),
    housekeeping: Instant,
    pub busy: bool,
    upgrade: Option<versions::Update>,
    version_note: String,
    sync_error: bool,
    has_collector: bool,
}
impl Hub {
    pub fn open() -> Result<Self> {
        Self::at(&pipe::home()?.join("feeds"))
    }
    pub(crate) fn at(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        crate::wardrobe::regular(dir, true)?;
        let lock = File::options()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(dir.join("active.lock"))?;
        lock.try_lock()?;
        let path = dir.join("work.sqlite3");
        let db = data::open(&path)?;
        data::init(&db)?;
        let owner = pipe::sid()?;
        db.execute_batch("BEGIN IMMEDIATE;
           UPDATE scopes SET stale=1;
           INSERT OR REPLACE INTO events(s,k,turn,stage)
           SELECT e.s,k,turn,'expired' FROM events e JOIN scopes USING(s)
           WHERE id='source.studio' AND stage NOT IN ('completed','ended','failed','cancelled','expired');
           INSERT OR REPLACE INTO events(s,k,turn,stage)
           SELECT e.s,k,turn,'stale-'||stage FROM events e JOIN scopes USING(s)
           WHERE id='source.codex' AND stage IN ('running','editing','approval','input','tool','waiting','blocked') AND stamp<unixepoch()-1800;
           UPDATE notices SET pending=0 WHERE s IN (SELECT s FROM scopes WHERE id='source.studio');
           COMMIT;")?;
        let mut hub = Self {
            path,
            db,
            workers: HashMap::new(),
            owner,
            _lock: lock,
            studio: HashMap::new(),
            studio_key: None,
            tick: Instant::now(),
            editing: false,
            actions: vec![],
            view: menu::View::default(),
            conflicts: (false, 0),
            housekeeping: Instant::now() - Duration::from_secs(10),
            busy: false,
            upgrade: None,
            version_note: String::new(),
            sync_error: false,
            has_collector: false,
        };
        hub.refresh()?;
        Ok(hub)
    }
    fn refresh(&mut self) -> Result<()> {
        self.has_collector=self.db.query_row("SELECT EXISTS(SELECT 1 FROM feed_grants JOIN scopes USING(s) JOIN packages USING(id) WHERE enabled AND owner=? AND secret_hash IS NOT NULL)",[&self.owner],|r|r.get(0))?;
        let mut q=self.db.prepare("SELECT s,id,epoch,digest FROM scopes JOIN packages USING(id) WHERE id NOT IN (SELECT id FROM feed_channels) AND enabled AND NOT paused AND owner=? AND s NOT IN (SELECT s FROM feed_health WHERE stopped)")?;
        let jobs = q
            .query_map([&self.owner], |r| {
                Ok(Job {
                    s: r.get(0)?,
                    id: r.get(1)?,
                    epoch: r.get(2)?,
                    digest: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        self.workers.retain(|s, _| jobs.iter().any(|j| j.s == *s));
        let key = jobs
            .iter()
            .find(|j| j.id == "source.studio")
            .map(|j| j.s.clone());
        if self.studio_key != key {
            self.studio.clear();
            self.studio_key = key;
        }
        for job in jobs {
            self.workers
                .entry(job.s.clone())
                .or_insert_with(|| job.spawn(self.path.clone()));
        }

        Ok(())
    }
    fn install(&mut self, p: &Package) -> Result<()> {
        let dest = pkg::dir(self.path.parent().unwrap(), &p.digest)?;
        ensure!(
            !self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM packages WHERE id=?)",
                [&p.id],
                |r| r.get::<_, bool>(0)
            )?,
            "来源已安装"
        );
        let tmp = dest.with_file_name(token()?);
        p.stage(&tmp)?;
        fs::rename(&tmp, &dest).context("安装目录已占用，请检查来源包残留")?;
        let tx = self.db.transaction()?;
        tx.execute("INSERT INTO packages VALUES(?,?,1)", [&p.id, &p.digest])?;
        tx.execute(
            "INSERT INTO feed_files(id,digest) VALUES(?,?)",
            [&p.id, &p.digest],
        )?;
        if p.m["collector_input"] == true {
            tx.execute("INSERT INTO feed_channels VALUES(?)", [&p.id])?;
        } else if p.id != "source.codex" {
            tx.execute(
                "INSERT INTO scopes(s,id,epoch,paused,root,identity,owner) VALUES(?,?,?,0,'','',?)",
                params![token()?, p.id, token()?, self.owner],
            )?;
        }
        tx.commit()?;
        self.refresh()
    }
    pub(crate) fn add(&mut self, p: &Path) -> Result<String> {
        let (root, identity) = scope::bind(p)?;
        let mut q = self
            .db
            .prepare("SELECT root FROM scopes WHERE id='source.codex'")?;
        for r in q.query_map([], |r| r.get::<_, String>(0))? {
            let other = r?;
            ensure!(
                !Path::new(&root).starts_with(&other) && !Path::new(&other).starts_with(&root),
                "目录与已有项目重叠，请先移除原授权"
            );
        }
        drop(q);
        let s = token()?;
        self.db.execute("INSERT INTO scopes(s,id,epoch,paused,root,identity,owner) VALUES(?,'source.codex',?,0,?,?,?)",params![s,token()?,root,identity,self.owner])?;
        self.refresh()?;
        Ok(s)
    }
    // Rotation is committed before cancelling processes. Even an in-flight reply cannot commit.
    fn change(&mut self, id: &str, project: Option<&str>, remove: bool, on: bool) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let digests = tx
            .prepare("SELECT digest FROM feed_files WHERE id=?")?
            .query_map([id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let keys = tx
            .prepare("SELECT s FROM scopes WHERE id=?1 AND (?2 IS NULL OR s=?2) AND (?3 OR s NOT IN (SELECT archived FROM feed_prior))")?
            .query_map(params![id, project,remove], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut cleanups = Vec::new();
        for s in &keys {
            if remove {
                cleanups.push(local::Plan::load(&tx, self.path.parent().unwrap(), s));
                tx.execute("DELETE FROM scopes WHERE s=?", [s])?;
                continue;
            }
            tx.execute("UPDATE scopes SET paused=CASE WHEN ?1 THEN ?2 ELSE paused END,epoch=?3,cursor=NULL,stale=1 WHERE s=?4",params![project.is_some(),!on,token()?,s])?;
            tx.execute("UPDATE notices SET pending=0 WHERE s=?", [s])?;
            tx.execute("UPDATE feed_grants SET secret_hash=NULL WHERE s=?", [s])?;
            tx.execute("DELETE FROM events WHERE s=?", [s])?;
            tx.execute("DELETE FROM feed_replay WHERE s=?", [s])?;
            tx.execute("DELETE FROM feed_watermarks WHERE s=?", [s])?;
            tx.execute("DELETE FROM feed_health WHERE s=?", [s])?;
            tx.execute("DELETE FROM seen WHERE s=?", [s])?;
        }
        if project.is_none() {
            if remove {
                tx.execute("DELETE FROM packages WHERE id=?", [id])?;
            } else {
                tx.execute("UPDATE packages SET enabled=? WHERE id=?", params![on, id])?;
            }
        }
        tx.commit()?;
        for s in keys {
            if let Some(w) = self.workers.remove(&s) {
                w.cancel.store(true, Ordering::Release);
                w.thread.thread().unpark();
                let start = Instant::now();
                while !w.thread.is_finished() && start.elapsed() < Duration::from_millis(950) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        self.refresh()?;
        let mut residual = vec![];
        for cleanup in cleanups {
            if let Err(e) = cleanup.and_then(|v| v.map(local::Plan::cleanup).transpose()) {
                residual.push(format!("{e:#}"));
            }
        }
        if project.is_none() && remove {
            for digest in digests {
                let dir = pkg::dir(self.path.parent().unwrap(), &digest)?;
                if !dir.try_exists()? {
                    continue;
                }
                crate::wardrobe::regular(&dir, true)?;
                for entry in fs::read_dir(&dir)? {
                    let path = entry?.path();
                    crate::wardrobe::regular(&path, false)?;
                    fs::remove_file(&path)
                        .with_context(|| format!("权限已撤销，文件清理失败 {}", path.display()))?;
                }
                fs::remove_dir(dir)?;
            }
        }
        ensure!(residual.is_empty(), "授权已撤销。{}", residual.join("\n"));
        Ok(())
    }
    fn clear_project(&mut self, s: &str) -> Result<()> {
        let fresh = token()?;
        let tx = self.db.transaction()?;
        ensure!(tx.execute("INSERT INTO scopes(s,id,epoch,paused,root,identity,owner,hook,hook_sha,hook_created)
        SELECT ?,id,?,paused,root,identity,owner,hook,hook_sha,hook_created FROM scopes WHERE s=? AND id='source.codex' AND owner=?",params![fresh,token()?,s,self.owner])?==1);
        tx.execute("UPDATE feed_labels SET s=? WHERE s=?", [&fresh, s])?;
        tx.execute("DELETE FROM scopes WHERE s=?", [s])?;
        tx.commit()?;
        self.refresh()
    }
    pub fn studio_enabled(&self) -> bool {
        self.studio_key.is_some()
    }
    // AIStudio sends explicit snapshots via the existing duplex navigation channel.
    fn sync_studio(&mut self, monitor: Option<&crate::monitor::Monitor>) -> Result<()> {
        let Some(s) = self.studio_key.clone() else {
            return Ok(());
        };
        let Some(m) = monitor else { return Ok(()) };
        let mut current = HashMap::new();
        for t in m
            .tasks
            .list()
            .into_iter()
            .filter(|t| !t.harness && t.peer.is_some())
        {
            // AIStudio allocates a task before the backend assigns its first turn.
            // The bridge also routes navigation by project + task, even across retries.
            let k = scope::hash(&s, &[&t.project, &t.row.id]);
            let stage = serde_json::to_value(t.row.state)?
                .as_str()
                .unwrap()
                .to_owned();
            current.insert(k, stage);
        }
        if self.studio == current {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        for (k, stage) in &current {
            if self.studio.get(k) != Some(stage) {
                scope::record(&tx, &s, k, "", stage)?;
            }
        }
        for (k, stage) in &self.studio {
            if !current.contains_key(k)
                && !matches!(
                    stage.as_str(),
                    "completed" | "cancelled" | "failed" | "ended"
                )
            {
                scope::record(&tx, &s, k, "", "expired")?;
                tx.execute("UPDATE notices SET pending=0 WHERE s=? AND k=?", [&s, k])?;
            }
        }
        tx.commit()?;
        self.studio = current;
        Ok(())
    }
    pub fn step(
        &mut self,
        m: Option<&crate::monitor::Monitor>,
        quiet: bool,
    ) -> Result<Option<String>> {
        if self.workers.is_empty() && !self.has_collector && self.upgrade.is_none() {
            self.editing = false;
            self.busy = false;
            return Ok(None);
        }
        if self.tick.elapsed() < Duration::from_millis(160) {
            return Ok(None);
        }
        self.tick = Instant::now();
        let result = self.poll_ui(m, quiet);
        self.sync_error = result.is_err();
        result
    }
    fn poll_ui(
        &mut self,
        m: Option<&crate::monitor::Monitor>,
        quiet: bool,
    ) -> Result<Option<String>> {
        self.sync_studio(m)?;
        if self.housekeeping.elapsed() >= Duration::from_secs(2) || self.upgrade.is_some() {
            self.maintain()?;
            self.housekeeping = Instant::now();
            self.db.execute("INSERT OR REPLACE INTO events(s,k,turn,stage) SELECT s,k,turn,'stale-'||stage FROM events WHERE stage IN ('running','editing','approval','input','tool','waiting','blocked') AND stamp<unixepoch()-1800",[])?;
        }
        (self.editing,self.busy)=self.db.query_row("SELECT coalesce(max(stage='editing'),0),count(*)>0 FROM events JOIN scopes USING(s) WHERE NOT stale AND stage IN ('running','editing','approval','input') AND id='source.codex'",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        data::take(&mut self.db, quiet)
    }
}
pub fn hook() -> Result<()> {
    let dir = pipe::home()?.join("feeds");
    let lock = File::options()
        .read(true)
        .write(true)
        .open(dir.join("active.lock"))?;
    ensure!(matches!(
        lock.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    let path = dir.join("work.sqlite3");
    let mut db = data::open(&path)?;
    let cwd = std::env::current_dir()?;
    let mut q=db.prepare("SELECT root,identity,s,epoch,digest FROM scopes JOIN packages USING(id) WHERE id='source.codex' AND enabled AND NOT paused AND owner=?1 AND (?2 IS NULL OR hook=?2)")?;
    let mut rows = q.query(params![pipe::sid()?, std::env::args().nth(2)])?;
    while let Some(r) = rows.next()? {
        if !scope::matches(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?, &cwd) {
            continue;
        }
        let s: String = r.get(2)?;
        let epoch: String = r.get(3)?;
        let _verified = pkg::installed(&path, "source.codex", &r.get::<_, String>(4)?)?;
        drop(rows);
        drop(q);
        return ingest::ingest(&mut db, &s, &epoch);
    }
    Ok(())
}

#[cfg(test)]
#[path = "feed_qa.rs"]
mod qa;

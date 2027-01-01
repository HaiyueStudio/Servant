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
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[path = "feed_hooks.rs"]
mod local;
#[path = "feed_menu.rs"]
mod menu;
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
    fn run(&self, path: &Path, cancel: &Arc<AtomicBool>) -> Result<()> {
        let mut db = data::open(path)?;
        let s = &self.s;
        scope::grant(&db, s, &self.epoch, &self.id)?;
        let owner = pipe::sid()?;
        let p = pkg::installed(path, &self.id, &self.digest)?;
        let mut cmd = p.command(path, s, &self.epoch);
        cmd.arg("--stdio");
        let mut rpc = if p.m["permissions"] == json!([]) {
            Process::isolated(cmd, &p.m, false, cancel.clone())?
        } else {
            Process::connect(cmd, &p.m, false, cancel.clone())?
        };
        while !cancel.load(Ordering::Acquire) {
            scope::grant(&db, s, &self.epoch, &self.id)?;
            let cursor: Option<String> = db.query_row(
                "SELECT cursor FROM scopes WHERE s=? AND epoch=? AND owner=?",
                [s, &self.epoch, &owner],
                |r| r.get(0),
            )?;
            let result = rpc.call(json!({"cursor":cursor}))?;
            if cancel.load(Ordering::Acquire) {
                break;
            }
            scope::grant(&db, s, &self.epoch, &self.id)?;
            data::apply(&mut db, s, &self.epoch, cursor.as_deref(), result)?;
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
            while !stop.load(Ordering::Acquire) {
                if self.run(&path, &stop).is_ok() {
                    break;
                }
                if let Ok(mut db) = data::open(&path)
                    && let Ok(tx) = db.transaction()
                    && tx
                        .execute(
                            "UPDATE scopes SET stale=1 WHERE s=? AND epoch=?",
                            [&self.s, &self.epoch],
                        )
                        .is_ok_and(|n| n == 1)
                    && tx
                        .execute("UPDATE notices SET pending=0 WHERE s=?", [&self.s])
                        .is_ok()
                {
                    let _ = tx.execute(
                        "UPDATE feed_prior SET failures=failures+1 WHERE id=?",
                        [&self.id],
                    );
                    let _ = tx.commit();
                }
                thread::park_timeout(Duration::from_secs(5));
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
    pub busy: bool,
    upgrade: Option<versions::Update>,
    version_note: String,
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
        db.execute_batch("UPDATE scopes SET stale=1;
           INSERT OR REPLACE INTO events(s,k,turn,stage) SELECT e.s,k,turn,'expired' FROM events e JOIN scopes USING(s) WHERE id IN ('source.studio','source.codex') AND stage NOT IN ('completed','ended','failed','cancelled','expired');
           UPDATE notices SET pending=0 WHERE s IN (SELECT s FROM scopes WHERE id IN ('source.studio','source.codex'));")?;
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
            busy: false,
            upgrade: None,
            version_note: String::new(),
        };
        hub.refresh()?;
        Ok(hub)
    }
    fn refresh(&mut self) -> Result<()> {
        let mut q=self.db.prepare("SELECT s,id,epoch,digest FROM scopes JOIN packages USING(id) WHERE enabled AND NOT paused AND owner=?")?;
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
        if p.id != "source.codex" {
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
            tx.execute("DELETE FROM events WHERE s=?", [s])?;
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
        if self.workers.is_empty() && self.upgrade.is_none() {
            self.editing = false;
            self.busy = false;
            return Ok(None);
        }
        if self.tick.elapsed() < Duration::from_millis(160) {
            return Ok(None);
        }
        self.tick = Instant::now();
        self.maintain()?;
        self.sync_studio(m)?;
        self.db.execute("INSERT OR REPLACE INTO events(s,k,turn,stage) SELECT s,k,turn,'expired' FROM events WHERE stage IN ('running','editing','approval','input','tool','waiting','blocked') AND stamp<unixepoch()-1800",[])?;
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
    let db = data::open(&path)?;
    let cwd = std::env::current_dir()?;
    let mut q=db.prepare("SELECT root,identity,s,epoch,digest FROM scopes JOIN packages USING(id) WHERE id='source.codex' AND enabled AND NOT paused AND owner=?1 AND (?2 IS NULL OR hook=?2)")?;
    let mut rows = q.query(params![pipe::sid()?, std::env::args().nth(2)])?;
    while let Some(r) = rows.next()? {
        if !scope::matches(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?, &cwd) {
            continue;
        }
        let s: String = r.get(2)?;
        let epoch: String = r.get(3)?;
        let p = pkg::installed(&path, "source.codex", &r.get::<_, String>(4)?)?;
        drop(rows);
        drop(q);
        drop(db);
        let mut child = p
            .command(&path, &s, &epoch)
            .current_dir(cwd)
            .creation_flags(0x08000000)
            .arg("--event")
            .stdin(Stdio::inherit())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let start = Instant::now();
        while child.try_wait()?.is_none() {
            if start.elapsed() > Duration::from_millis(1300) {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        break;
    }
    Ok(())
}

#[cfg(test)]
#[path = "feed_qa.rs"]
mod qa;

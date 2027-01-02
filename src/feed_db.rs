//! Host-owned work.feed v1 data. No provider has a database handle.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_millis(400))?;
    db.execute_batch("PRAGMA foreign_keys=ON;PRAGMA secure_delete=ON;")?;
    Ok(db)
}
pub fn plain(s: &str, n: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= n
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

pub fn init(db: &Connection) -> Result<()> {
    // Older builds counted all connection errors. Do not inherit unclassified
    // strikes as evidence against a package when upgrading an existing store.
    let legacy = !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='feed_health')",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    let tx = db.unchecked_transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS packages(id TEXT PRIMARY KEY,digest TEXT,enabled INTEGER);
    CREATE TABLE IF NOT EXISTS scopes(s TEXT PRIMARY KEY,id TEXT REFERENCES packages ON DELETE CASCADE,
      epoch TEXT,paused INTEGER,root TEXT,identity TEXT,owner TEXT,cursor TEXT,stale INTEGER DEFAULT 1,synced INTEGER,hook TEXT,hook_sha TEXT,hook_created INTEGER);
    CREATE TABLE IF NOT EXISTS feed_channels(id TEXT PRIMARY KEY REFERENCES packages ON DELETE CASCADE);
    CREATE TABLE IF NOT EXISTS feed_grants(s TEXT PRIMARY KEY REFERENCES scopes ON DELETE CASCADE,
        account TEXT NOT NULL, area TEXT NOT NULL, secret_hash TEXT UNIQUE, epoch TEXT NOT NULL,digest TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS feed_labels(s TEXT PRIMARY KEY REFERENCES scopes ON DELETE CASCADE,name TEXT);
    CREATE TABLE IF NOT EXISTS feed_conflicts(id TEXT REFERENCES packages ON DELETE CASCADE,owner TEXT,
        k TEXT,rev INTEGER,title TEXT,manual TEXT,local TEXT,snooze INTEGER);
    CREATE TABLE IF NOT EXISTS feed_sequence(s TEXT PRIMARY KEY REFERENCES scopes ON DELETE CASCADE, generation INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS feed_replay(s TEXT REFERENCES scopes ON DELETE CASCADE,k TEXT,rev INTEGER,ready INTEGER,pending INTEGER,snooze INTEGER,PRIMARY KEY(s,k));
    CREATE TABLE IF NOT EXISTS feed_watermarks(s TEXT PRIMARY KEY REFERENCES scopes ON DELETE CASCADE,epoch TEXT,n INTEGER);
    CREATE TABLE IF NOT EXISTS feed_health(s TEXT PRIMARY KEY REFERENCES scopes ON DELETE CASCADE,
      reason TEXT NOT NULL DEFAULT '', stopped INTEGER NOT NULL DEFAULT 0, gap INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS feed_prior(id TEXT PRIMARY KEY REFERENCES packages ON DELETE CASCADE,archived TEXT REFERENCES scopes ON DELETE CASCADE,digest TEXT,failures INTEGER DEFAULT 0);
    CREATE TABLE IF NOT EXISTS feed_files(id TEXT REFERENCES packages ON DELETE CASCADE,digest TEXT PRIMARY KEY,bad INTEGER DEFAULT 0);
    INSERT OR IGNORE INTO feed_files(id,digest) SELECT id,digest FROM packages;
    CREATE TABLE IF NOT EXISTS facts(s TEXT REFERENCES scopes ON DELETE CASCADE,k TEXT,rev INTEGER,state TEXT,
      body TEXT,title TEXT,step TEXT,local TEXT DEFAULT '',manual TEXT,snooze INTEGER DEFAULT 0,
      ready INTEGER DEFAULT 0,changed INTEGER,PRIMARY KEY(s,k));
    CREATE TABLE IF NOT EXISTS notices(s TEXT,k TEXT,ready INTEGER,kind TEXT,pending INTEGER,
      PRIMARY KEY(s,k,ready,kind),FOREIGN KEY(s,k) REFERENCES facts ON DELETE CASCADE);
    CREATE INDEX IF NOT EXISTS queued_notices ON notices(s,k) WHERE pending;
    CREATE TABLE IF NOT EXISTS saved(title TEXT,step TEXT,PRIMARY KEY(title,step));
    CREATE TABLE IF NOT EXISTS events(n INTEGER PRIMARY KEY AUTOINCREMENT,s TEXT REFERENCES scopes ON DELETE CASCADE,
      k TEXT,turn TEXT,stage TEXT,stamp INTEGER DEFAULT(unixepoch()),UNIQUE(s,k));
    CREATE TABLE IF NOT EXISTS seen(s TEXT REFERENCES scopes ON DELETE CASCADE,t TEXT,PRIMARY KEY(s,t));")?;
    // Older rows had only implicit rowids, which may be reused after deletion.
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('feed_conflicts') WHERE name='number')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        tx.execute_batch("ALTER TABLE feed_conflicts RENAME TO legacy_conflicts;
          CREATE TABLE feed_conflicts(number INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT REFERENCES packages ON DELETE CASCADE,
          owner TEXT,k TEXT,rev INTEGER,title TEXT,manual TEXT,local TEXT,snooze INTEGER,archived INTEGER NOT NULL DEFAULT 0);
          INSERT INTO feed_conflicts(number,id,owner,k,rev,title,manual,local,snooze)
          SELECT rowid,* FROM legacy_conflicts;
          DROP TABLE legacy_conflicts;
          CREATE INDEX feed_conflict_pages ON feed_conflicts(owner,archived,number);")?;
    }
    if legacy {
        tx.execute("UPDATE feed_prior SET failures=0", [])?;
    }
    tx.commit()?;
    Ok(())
}
#[derive(Debug)]
pub struct RevisionConflict;
impl std::fmt::Display for RevisionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("来源在同一修订下返回了不同内容")
    }
}
impl std::error::Error for RevisionConflict {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    baseline: bool,
    next_cursor: String,
    items: Vec<Item>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    key: String,
    revision: i64,
    state: String,
    title: String,
    next: String,
    evidence: Vec<String>,
}

impl Item {
    fn valid(&self) -> bool {
        reference(&self.key)
            && self.revision > 0
            && matches!(
                self.state.as_str(),
                "waiting" | "unknown" | "actionable" | "done" | "withdrawn"
            )
            && plain(&self.title, 100)
            && plain(&self.next, 240)
            && (1..=8).contains(&self.evidence.len())
            && self.evidence.iter().all(|e| reference(e))
    }
}
fn reference(s: &str) -> bool {
    plain(s, 128) && !s.contains(['\\', '/', '<', '>', '@', ' ', '&', '?', '='])
}
// Reject unknown fields and non-card data before crossing the provider boundary.
pub fn validate_input(value: &serde_json::Value) -> Result<()> {
    let batch: Batch = serde_json::from_value(value.clone())?;
    ensure!(batch.items.len() <= 256);
    let mut keys = std::collections::HashSet::new();
    for f in &batch.items {
        ensure!(f.valid() && keys.insert(&f.key));
    }
    Ok(())
}
#[cfg(test)]
pub fn apply(
    db: &mut Connection,
    s: &str,
    epoch: &str,
    cursor: Option<&str>,
    result: serde_json::Value,
) -> Result<()> {
    apply_pages(db, s, epoch, cursor, vec![result])
}
pub fn apply_pages(
    db: &mut Connection,
    s: &str,
    epoch: &str,
    cursor: Option<&str>,
    pages: Vec<serde_json::Value>,
) -> Result<()> {
    ensure!(!pages.is_empty() && pages.len() <= 128 && (cursor.is_none() || pages.len() == 1));
    let mut all = None::<Batch>;
    for page in pages {
        let mut part: Batch = serde_json::from_value(page)?;
        ensure!(part.baseline == cursor.is_none() && plain(&part.next_cursor, 512));
        ensure!(
            part.items.len() <= 256,
            "work.feed/v1 每页最多 256 项，请启用快照分页"
        );
        if let Some(first) = &mut all {
            ensure!(first.next_cursor == part.next_cursor);
            first.items.append(&mut part.items);
        } else {
            all = Some(part)
        }
    }
    let b = all.context("缺少基线")?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(tx.execute("UPDATE scopes SET cursor=?4,stale=0,synced=CASE WHEN stale OR cursor IS NOT ?4 OR synced<unixepoch()-60 THEN unixepoch() ELSE synced END WHERE s=?1 AND epoch=?2 AND cursor IS ?3 AND paused=0 AND id IN (SELECT id FROM packages WHERE enabled)",params![s,epoch,cursor,b.next_cursor])?==1,"读取位置或授权已失效");
    tx.execute("UPDATE feed_prior SET failures=0 WHERE failures>0 AND id=(SELECT id FROM scopes WHERE s=?)",[s])?;
    tx.execute("UPDATE feed_health SET reason=CASE WHEN gap THEN '已重新同步，历史可能缺失' ELSE '' END,stopped=0 WHERE s=? AND (stopped OR reason<>'')",[s])?;
    if b.baseline || !b.items.is_empty() {
        tx.execute("INSERT INTO feed_sequence VALUES(?,1) ON CONFLICT(s) DO UPDATE SET generation=generation+1",[s])?;
    }
    let mut keys = std::collections::HashSet::new();
    if b.baseline {
        tx.execute("DELETE FROM feed_watermarks WHERE s=?", [s])?;
        // Only a complete snapshot can confirm which previously queued cards still exist.
        tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS baseline_keys(k TEXT PRIMARY KEY); DELETE FROM baseline_keys;")?;
    }
    for f in &b.items {
        let k = &f.key;
        ensure!(f.valid() && keys.insert(k));
        if b.baseline {
            tx.execute("INSERT INTO baseline_keys VALUES(?)", [k])?;
        }
        let body = serde_json::to_string(f)?;
        let old = tx
            .query_row(
                "SELECT rev,body,state FROM facts WHERE s=? AND k=?",
                [s, k],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((rev, prev, _)) = &old {
            if f.revision == *rev && prev != &body {
                bail!(RevisionConflict)
            }
            ensure!(!b.baseline || f.revision >= *rev, "基线修订倒退");
            if b.baseline && f.revision == *rev {
                // A key omitted from an older snapshot may reappear unchanged.
                tx.execute(
                    "UPDATE facts SET state=? WHERE s=? AND k=? AND state<>?",
                    [&f.state, s, k, &f.state],
                )?;
            }
            if f.revision <= *rev {
                continue;
            }
        }
        let edge = f.state == "actionable" && old.is_none_or(|(_, _, v)| v != "actionable");
        tx.execute("INSERT INTO facts(s,k,rev,body,state,title,step,ready,changed) VALUES(?,?,?,?,?,?,?,?,unixepoch())
          ON CONFLICT(s,k) DO UPDATE SET rev=excluded.rev,body=excluded.body,state=excluded.state,title=excluded.title,step=excluded.step,snooze=CASE WHEN excluded.ready THEN 0 ELSE snooze END,ready=ready+excluded.ready,changed=unixepoch()",params![s,k,f.revision,body,f.state,f.title,f.next,edge])?;
        if f.state != "actionable" || edge {
            tx.execute("UPDATE notices SET pending=0 WHERE s=? AND k=?", [s, k])?;
        }
        if edge && !b.baseline {
            tx.execute("INSERT INTO notices SELECT s,k,ready,'ready',1 FROM facts WHERE s=? AND k=? AND local='' ",[s,k])?;
        }
    }
    if b.baseline {
        tx.execute(
            "UPDATE notices SET pending=0 WHERE s=? AND k NOT IN (SELECT k FROM baseline_keys)",
            [s],
        )?;
        tx.execute("UPDATE facts SET state='withdrawn' WHERE s=? AND k NOT IN (SELECT k FROM baseline_keys) AND state NOT IN ('done','withdrawn')",[s])?;
    }
    reconcile_delivery(&tx, s, b.baseline)?;
    tx.commit()?;
    Ok(())
}

// A restored program may need multiple pages to catch up. Never deliver its
// archived text before the last observed revision of the same item is reached.
fn reconcile_delivery(tx: &rusqlite::Transaction<'_>, s: &str, baseline: bool) -> Result<()> {
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM feed_replay WHERE s=?)",
        [s],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    if baseline {
        tx.execute(
            "DELETE FROM feed_replay WHERE s=? AND k NOT IN (SELECT k FROM baseline_keys)",
            [s],
        )?;
    }
    tx.execute("UPDATE notices SET pending=0 WHERE s=?1 AND k IN
        (SELECT r.k FROM feed_replay r JOIN facts f USING(s,k) WHERE r.s=?1 AND f.rev>=r.rev AND f.ready<=r.ready)",[s])?;
    tx.execute(
        "INSERT INTO notices(s,k,ready,kind,pending)
        SELECT r.s,r.k,r.ready,'ready',1 FROM feed_replay r JOIN facts f USING(s,k,ready)
        WHERE r.s=? AND r.pending AND f.rev>=r.rev AND f.state='actionable' AND f.local=''
        ON CONFLICT(s,k,ready,kind) DO UPDATE SET pending=1",
        [s],
    )?;
    tx.execute("UPDATE facts AS f SET snooze=r.snooze FROM feed_replay r
        WHERE f.s=? AND r.s=f.s AND r.k=f.k AND r.ready=f.ready AND f.rev>=r.rev AND f.state='actionable' AND r.pending",[s])?;
    tx.execute(
        "DELETE FROM feed_replay AS r WHERE s=? AND EXISTS
        (SELECT 1 FROM facts f WHERE f.s=r.s AND f.k=r.k AND f.rev>=r.rev)",
        [s],
    )?;
    Ok(())
}

// Called under the same write transaction that validated the menu stamp.
pub fn snooze(
    tx: &rusqlite::Transaction<'_>,
    s: &str,
    k: &str,
    ready: i64,
    seconds: i64,
) -> Result<()> {
    ensure!(seconds>0 && tx.execute("UPDATE facts SET snooze=unixepoch()+?1
        WHERE s=?2 AND k=?3 AND ready=?4 AND state='actionable' AND local=''
        AND EXISTS(SELECT 1 FROM scopes JOIN packages USING(id) WHERE s=?2 AND NOT paused AND NOT stale AND enabled
          AND NOT EXISTS(SELECT 1 FROM feed_replay WHERE s=?2 AND k=?3)
          AND (id NOT IN ('source.codex','source.studio') OR EXISTS(SELECT 1 FROM events e WHERE e.s=?2 AND e.k=?3 AND e.n=facts.rev)))",
        params![seconds,s,k,ready])?==1,"事项已变化或来源未同步，无法预约");
    tx.execute(
        "INSERT INTO notices VALUES(?,?,?,'ready',1)
        ON CONFLICT(s,k,ready,kind) DO UPDATE SET pending=1",
        params![s, k, ready],
    )?;
    Ok(())
}

pub fn take(db: &mut Connection, quiet: bool) -> Result<Option<String>> {
    if quiet {
        return Ok(None);
    }
    // Avoid taking a write reservation on every idle UI tick.
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM notices WHERE pending)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let sid = crate::pipe::sid()?;
    let n=tx.query_row("SELECT n.rowid,id,title,coalesce(manual,step),root,identity,owner
      FROM notices n JOIN facts USING(s,k,ready) JOIN scopes USING(s) JOIN packages USING(id)
      WHERE owner=? AND pending AND state='actionable' AND local='' AND snooze<=unixepoch() AND enabled AND NOT stale AND NOT paused
      AND NOT EXISTS(SELECT 1 FROM feed_replay r WHERE r.s=n.s AND r.k=n.k)
      AND (id NOT IN ('source.codex','source.studio') OR EXISTS (SELECT 1 FROM events e WHERE e.s=n.s AND e.k=n.k AND e.n=rev))
      ORDER BY n.rowid LIMIT 1",[&sid],|r|Ok((r.get::<_,i64>(0)?,format!("{} · {}　{}",r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?),r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?))).optional()?;
    if let Some((_, _, root, id, owner)) = &n
        && (owner != &sid
            || (!root.is_empty() && !crate::feed_scope::matches(root, id, Path::new(root))))
    {
        return Ok(None);
    }
    if let Some((i, ..)) = &n {
        tx.execute("UPDATE notices SET pending=0 WHERE rowid=?", [i])?;
    }
    tx.commit()?;
    Ok(n.map(|(_, v, ..)| v))
}

//! Host-owned work.feed v1 data. Only the two pinned adapters can access the event table.
pub use crate::feed_scope::{open, plain};
use anyhow::{Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS packages(id TEXT PRIMARY KEY,digest TEXT,enabled INTEGER);
    CREATE TABLE IF NOT EXISTS scopes(s TEXT PRIMARY KEY,id TEXT REFERENCES packages ON DELETE CASCADE,
      epoch TEXT,paused INTEGER,root TEXT,identity TEXT,owner TEXT,cursor TEXT,stale INTEGER DEFAULT 1,synced INTEGER,hook TEXT,hook_sha TEXT,hook_created INTEGER);
    CREATE TABLE IF NOT EXISTS feed_prior(id TEXT PRIMARY KEY REFERENCES packages ON DELETE CASCADE,archived TEXT REFERENCES scopes ON DELETE CASCADE,digest TEXT,failures INTEGER DEFAULT 0);
    CREATE TABLE IF NOT EXISTS feed_files(id TEXT REFERENCES packages ON DELETE CASCADE,digest TEXT PRIMARY KEY,bad INTEGER DEFAULT 0);
    INSERT OR IGNORE INTO feed_files(id,digest) SELECT id,digest FROM packages;
    CREATE TABLE IF NOT EXISTS facts(s TEXT REFERENCES scopes ON DELETE CASCADE,k TEXT,rev INTEGER,state TEXT,
      body TEXT,title TEXT,step TEXT,local TEXT DEFAULT '',manual TEXT,snooze INTEGER DEFAULT 0,
      ready INTEGER DEFAULT 0,changed INTEGER,PRIMARY KEY(s,k));
    CREATE TABLE IF NOT EXISTS notices(s TEXT,k TEXT,ready INTEGER,kind TEXT,pending INTEGER,
      PRIMARY KEY(s,k,ready,kind),FOREIGN KEY(s,k) REFERENCES facts ON DELETE CASCADE);
    CREATE TABLE IF NOT EXISTS saved(title TEXT,step TEXT,PRIMARY KEY(title,step));
    CREATE TABLE IF NOT EXISTS events(n INTEGER PRIMARY KEY AUTOINCREMENT,s TEXT REFERENCES scopes ON DELETE CASCADE,
      k TEXT,turn TEXT,stage TEXT,stamp INTEGER DEFAULT(unixepoch()),UNIQUE(s,k));
    CREATE TABLE IF NOT EXISTS seen(s TEXT REFERENCES scopes ON DELETE CASCADE,t TEXT,PRIMARY KEY(s,t));")?;
    Ok(())
}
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

fn reference(s: &str) -> bool {
    plain(s, 128) && !s.contains(['\\', '/', '<', '>', '@', ' ', '&', '?', '='])
}
pub fn apply(
    db: &mut Connection,
    s: &str,
    epoch: &str,
    cursor: Option<&str>,
    result: serde_json::Value,
) -> Result<()> {
    let b: Batch = serde_json::from_value(result)?;
    ensure!(b.baseline == cursor.is_none() && plain(&b.next_cursor, 512) && b.items.len() <= 256);
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(tx.execute("UPDATE scopes SET cursor=?4,stale=0,synced=CASE WHEN stale OR cursor IS NOT ?4 OR synced<unixepoch()-60 THEN unixepoch() ELSE synced END WHERE s=?1 AND epoch=?2 AND cursor IS ?3 AND paused=0 AND id IN (SELECT id FROM packages WHERE enabled)",params![s,epoch,cursor,b.next_cursor])?==1,"读取位置或授权已失效");
    tx.execute("UPDATE feed_prior SET failures=0 WHERE failures>0 AND id=(SELECT id FROM scopes WHERE s=?)",[s])?;
    let mut keys = std::collections::HashSet::new();
    for f in &b.items {
        let k = &f.key;
        ensure!(
            reference(k)
                && keys.insert(k)
                && f.revision > 0
                && matches!(
                    f.state.as_str(),
                    "waiting" | "unknown" | "actionable" | "done" | "withdrawn"
                )
                && plain(&f.title, 100)
                && plain(&f.next, 240)
                && (1..=8).contains(&f.evidence.len())
                && f.evidence.iter().all(|e| reference(e))
        );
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
                bail!("同一修订内容冲突")
            }
            if f.revision <= *rev {
                continue;
            }
        }
        let edge = f.state == "actionable" && old.is_none_or(|(_, _, v)| v != "actionable");
        tx.execute("INSERT INTO facts(s,k,rev,body,state,title,step,ready,changed) VALUES(?,?,?,?,?,?,?,?,unixepoch())
          ON CONFLICT(s,k) DO UPDATE SET rev=excluded.rev,body=excluded.body,state=excluded.state,title=excluded.title,step=excluded.step,ready=ready+excluded.ready,changed=unixepoch()",params![s,k,f.revision,body,f.state,f.title,f.next,edge])?;
        if f.state != "actionable" || b.baseline {
            tx.execute("UPDATE notices SET pending=0 WHERE s=? AND k=?", [s, k])?;
        }
        if edge && !b.baseline {
            tx.execute("INSERT INTO notices SELECT s,k,ready,'ready',1 FROM facts WHERE s=? AND k=? AND local='' ",[s,k])?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn take(db: &mut Connection, quiet: bool) -> Result<Option<String>> {
    if quiet {
        return Ok(None);
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let n=tx.query_row("SELECT n.rowid,id,title,coalesce(manual,step),root,identity,owner
      FROM notices n JOIN facts USING(s,k,ready) JOIN scopes USING(s) JOIN packages USING(id)
      WHERE pending AND state='actionable' AND local='' AND snooze<=unixepoch() AND enabled AND NOT stale AND NOT paused
      AND (id NOT IN ('source.codex','source.studio') OR EXISTS (SELECT 1 FROM events e WHERE e.s=n.s AND e.k=n.k AND e.n=rev))
      ORDER BY n.rowid LIMIT 1",[],|r|Ok((r.get::<_,i64>(0)?,format!("{} · {}　{}",r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?),r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?))).optional()?;
    if let Some((_, _, root, id, owner)) = &n
        && (owner != &crate::pipe::sid()?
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

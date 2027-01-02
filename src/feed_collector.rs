//! Opt-in, one-way collector ingress. No provider sees the secret, SID,
//! account, scope or store path. The producer retains all platform credentials.
use super::*;
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;

fn opaque(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn fingerprint(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

impl Hub {
    pub(super) fn bind_collector(
        &mut self,
        id: &str,
        account: &str,
        area: &str,
        secret: &str,
    ) -> Result<String> {
        ensure!(
            opaque(account)
                && opaque(area)
                && secret.len() == 64
                && secret.bytes().all(|b| b.is_ascii_hexdigit()),
            "请使用不含空格的账号和范围代号"
        );
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let digest: String = tx.query_row(
            "SELECT digest FROM feed_channels JOIN packages USING(id) WHERE id=? AND enabled",
            [id],
            |r| r.get(0),
        )?;
        let existing=tx.query_row("SELECT s FROM feed_grants JOIN scopes USING(s) WHERE owner=? AND id=? AND account=? AND area=?",
            params![self.owner,id,account,area],|r|r.get::<_,String>(0)).optional()?;
        let epoch = token()?;
        let s = if let Some(s) = existing {
            tx.execute(
                "UPDATE scopes SET epoch=?,stale=1,cursor=NULL WHERE s=?",
                [&epoch, &s],
            )?;
            tx.execute("UPDATE notices SET pending=0 WHERE s=?", [&s])?;
            s
        } else {
            let s = token()?;
            tx.execute(
                "INSERT INTO scopes(s,id,epoch,paused,root,identity,owner) VALUES(?,?,?,0,'','',?)",
                params![s, id, epoch, self.owner],
            )?;
            tx.execute(
                "INSERT INTO feed_labels VALUES(?,?)",
                params![s, format!("{account} · {area}")],
            )?;
            s
        };
        tx.execute(
            "INSERT INTO feed_grants VALUES(?,?,?,?,?,?) ON CONFLICT(s) DO UPDATE SET
            secret_hash=excluded.secret_hash,epoch=excluded.epoch,digest=excluded.digest",
            params![s, account, area, fingerprint(secret), epoch, digest],
        )?;
        tx.commit()?;
        self.refresh()?;
        Ok(s)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    id: String,
    account: String,
    area: String,
    secret: String,
    sequence: u64,
    batch: Value,
}
pub(crate) fn import() -> Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(crate::protocol::LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= crate::protocol::LIMIT);
    let input: Envelope = serde_json::from_slice(&bytes)?;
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
    let (s,epoch,digest,cursor):(String,String,String,Option<String>)=db.query_row(
        "SELECT s.s,s.epoch,p.digest,s.cursor FROM scopes s JOIN packages p ON s.id=p.id
         JOIN feed_grants g ON g.s=s.s AND g.epoch=s.epoch AND g.digest=p.digest
         JOIN feed_channels c ON c.id=p.id
         WHERE p.id=? AND g.account=? AND g.area=? AND g.secret_hash=? AND s.owner=? AND p.enabled AND NOT s.paused",
        params![input.id,input.account,input.area,fingerprint(&input.secret),pipe::sid()?],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let previous = cursor.as_deref().unwrap_or("0").parse::<u64>()?;
    ensure!(
        previous.checked_add(1) == Some(input.sequence)
            && input.batch["baseline"] == cursor.is_none()
            && input.batch["next_cursor"].as_str() == Some(input.sequence.to_string().as_str())
    );
    data::validate_input(&input.batch)?;
    let package = pkg::installed(&path, &input.id, &digest)?;
    ensure!(package.m["collector_input"] == true && package.m["permissions"] == json!([]));
    let mut rpc = Process::isolated(package.command(), &package.m, false, Arc::default())?;
    let result = rpc.call(json!({"cursor":cursor,"batch":input.batch}))?;
    ensure!(result == input.batch);
    // Epoch rotation and cursor compare-and-set also reject in-flight revocation or a concurrent replay.
    scope::grant(&db, &s, &epoch, &input.id)?;
    data::apply_pages(&mut db, &s, &epoch, cursor.as_deref(), vec![result])
}

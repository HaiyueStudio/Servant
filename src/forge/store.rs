//! Host-only registry. A receipt is bound to one scope, artifact and revision.
//! No prompt, folder, file name or execution approval is retained.
use super::{
    engine::{Bundle, LABELS, goal},
    report,
};
use crate::memory::{Memory, now};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};

pub const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS forge_pending(
 id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT UNIQUE NOT NULL, goal INTEGER NOT NULL,
 lesson_id INTEGER REFERENCES lesson(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS forge_audit(
 id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, decision TEXT NOT NULL,
 digest TEXT NOT NULL, stamp INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS forge_tool(
 scope TEXT NOT NULL,slot INTEGER NOT NULL CHECK(slot IN (0,1)),receipt INTEGER NOT NULL REFERENCES forge_audit(id),
 payload BLOB NOT NULL, PRIMARY KEY(scope,slot)) WITHOUT ROWID;";

#[derive(Debug)]
pub struct Request {
    pub id: i64,
    scope: String,
    pub goal: u8,
}
impl Request {
    pub fn open(m: &Memory, text: &str) -> Result<Self> {
        let g = goal(text).context("目前支持截图归档清单。其他需求可保留在待开发队列。")?;
        let key = crate::learning::key(text);
        let origin: Option<(i64, String)> =
            m.db.query_row(
                "SELECT id,state FROM lesson WHERE scope=? AND key=?",
                params![m.scope, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        ensure!(
            !origin.as_ref().is_some_and(|(_, s)| s == "已拒绝"),
            "这条需求已拒绝，请先在学习面板中更新。"
        );
        let id = m.db.query_row(
            "INSERT OR REPLACE INTO forge_pending(scope,goal,lesson_id) VALUES(?,?,?) RETURNING id",
            params![m.scope, g, origin.map(|row| row.0)],
            |r| r.get(0),
        )?;
        Ok(Self {
            id,
            scope: m.scope.clone(),
            goal: g,
        })
    }
    pub fn live(&self, m: &Memory) -> Result<bool> {
        Ok(self.scope == m.scope
            && m.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM forge_pending WHERE id=? AND scope=? AND goal=?)",
                params![self.id, m.scope, self.goal],
                |r| r.get(0),
            )?)
    }
    pub fn cancel(&self, m: &Memory) -> Result<()> {
        m.db.execute(
            "DELETE FROM forge_pending WHERE id=? AND scope=?",
            params![self.id, self.scope],
        )?;
        Ok(())
    }
}
pub struct Installed {
    pub receipt: i64,
    pub bundle: Bundle,
    pub digest: String,
}
impl Installed {
    pub fn label(&self) -> String {
        format!(
            "版本 {}  ·  {}  ·  {}",
            self.receipt,
            LABELS[self.bundle.goal() as usize],
            &self.digest[..12]
        )
    }
}
fn read(m: &Memory, target: &str, slot: i64) -> Result<Option<Installed>> {
    let result=m.db.query_row("SELECT t.receipt,CASE WHEN length(t.payload)<=8192 THEN t.payload END,a.digest,a.scope,a.decision
        FROM forge_tool t LEFT JOIN forge_audit a ON t.receipt=a.id WHERE t.scope=? AND t.slot=?",
        params![target,slot],|r|Ok((r.get(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))).optional()?;
    let Some((receipt, payload, digest, scope, decision)) = result else {
        return Ok(None);
    };
    let bundle: Bundle = serde_json::from_slice(&payload)?;
    ensure!(
        scope == target && decision == "install" && digest == bundle.digest()?,
        "安装记录或内容摘要不一致"
    );
    bundle.certify(bundle.goal())?;
    Ok(Some(Installed {
        receipt,
        bundle,
        digest,
    }))
}
pub fn available(m: &Memory, target: &str, q: &str) -> bool {
    goal(q).is_some_and(|g| matches!(read(m,target,0),Ok(Some(tool)) if tool.bundle.goal()==g))
}
pub fn active(m: &Memory) -> Result<Option<Installed>> {
    read(m, &m.scope, 0)
}
pub fn prior(m: &Memory) -> Result<Option<Installed>> {
    read(m, &m.scope, 1)
}
pub struct Review {
    pub request: Request,
    pub package: Bundle,
    pub preview: String,
    pub digest: String,
    before: Option<i64>,
}
impl Review {
    pub fn prepare(m: &Memory, request: Request, bundle: Bundle) -> Result<Self> {
        ensure!(request.live(m)?, "需求已取消或来源已删除");
        bundle.certify(request.goal)?;
        let sample = report::sample(&mut bundle.load(request.goal)?)?;
        let old = active(m)?;
        let before = old.as_ref().map(|v| v.receipt);
        let from = old.map_or_else(|| "未安装".into(), |v| v.label());
        let digest = bundle.digest()?;
        let preview = format!(
            "{}  →  {}\r\n{}\r\n权限  image.dimensions-date  ·  {}\r\n每次单独选择 PNG，只接收日期、宽高。无网络、文件写入或桌面权限。\r\n4 条自测、7 条宿主用例及合成图已通过。\r\nSHA-256  {}\r\n\r\n{}",
            from,
            LABELS[request.goal as usize],
            bundle.draft.notes,
            if before.is_none() {
                "新增"
            } else {
                "无新增"
            },
            digest,
            sample
        );
        Ok(Self {
            request,
            package: bundle,
            preview,
            digest,
            before,
        })
    }
    pub fn decide(self, m: &mut Memory, accept: bool) -> Result<()> {
        ensure!(
            self.request.live(m)? && self.digest == self.package.digest()?,
            "候选已过期"
        );
        let tx = m.db.transaction()?;
        let lesson: Option<i64> = tx.query_row(
            "DELETE FROM forge_pending WHERE id=? AND scope=? AND goal=? RETURNING lesson_id",
            params![self.request.id, m.scope, self.request.goal],
            |r| r.get(0),
        )?;
        let previous: Option<i64> = tx
            .query_row(
                "SELECT receipt FROM forge_tool WHERE scope=? AND slot=0",
                [&m.scope],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(self.before == previous, "安装状态已改变，需重新审核");
        tx.execute(
            "INSERT INTO forge_audit(scope,decision,digest,stamp) VALUES(?,?,?,?)",
            params![
                m.scope,
                if accept { "install" } else { "decline" },
                self.digest,
                now()
            ],
        )?;
        let receipt = tx.last_insert_rowid();
        if accept {
            self.package.certify(self.request.goal)?;
            tx.execute(
                "DELETE FROM forge_tool WHERE scope=? AND slot=1",
                [&m.scope],
            )?;
            tx.execute(
                "UPDATE forge_tool SET slot=1 WHERE scope=? AND slot=0",
                [&m.scope],
            )?;
            tx.execute(
                "INSERT INTO forge_tool(scope,slot,receipt,payload) VALUES(?,0,?,?)",
                params![m.scope, receipt, serde_json::to_vec(&self.package)?],
            )?;
            tx.execute(
                "DELETE FROM lesson WHERE id=? AND scope=? AND state='待开发'",
                params![lesson, m.scope],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
pub fn remove(m: &mut Memory, rollback: bool) -> Result<()> {
    let old = if rollback {
        Some(prior(m)?.context("没有可回滚的版本")?)
    } else {
        None
    };
    let tx = m.db.transaction()?;
    tx.execute("DELETE FROM forge_pending WHERE scope=?", [&m.scope])?;
    tx.execute(
        "DELETE FROM forge_tool WHERE scope=? AND slot=0",
        [&m.scope],
    )?;
    if let Some(ref item) = old {
        ensure!(
            tx.execute(
                "UPDATE forge_tool SET slot=0 WHERE scope=? AND slot=1 AND receipt=?",
                params![m.scope, item.receipt]
            )? == 1
        );
    } else {
        tx.execute("DELETE FROM forge_tool WHERE scope=?", [&m.scope])?;
    }
    tx.execute(
        "INSERT INTO forge_audit(scope,decision,digest,stamp) VALUES(?,?,?,?)",
        params![
            m.scope,
            if rollback { "rollback" } else { "disable" },
            old.map(|v| v.digest).unwrap_or_default(),
            now()
        ],
    )?;
    tx.commit()?;
    Ok(())
}
pub fn history(m: &Memory) -> Result<String> {
    let mut query=m.db.prepare("SELECT id,strftime('%Y-%m-%d %H:%M',stamp,'unixepoch','localtime'),decision,substr(digest,1,12) FROM forge_audit WHERE scope=? ORDER BY id DESC LIMIT 20")?;
    let entries = query
        .query_map([&m.scope], |r| {
            let decision = match r.get::<_, String>(2)?.as_str() {
                "install" => "批准安装",
                "decline" => "拒绝安装",
                "rollback" => "回滚",
                _ => "停用",
            };
            Ok(format!(
                "#{}   {}   {}   {}",
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                decision,
                r.get::<_, String>(3)?
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(format!(
        "{}   ·   最近 20 条审批记录\r\n\r\n{}",
        m.scope,
        entries.join("\r\n")
    ))
}

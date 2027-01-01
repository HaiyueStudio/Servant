use crate::tasks::{Packet, Reason};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::path::Path;

const WEEK: i64 = 7 * 86400;
pub struct Journal {
    pub(crate) db: Connection,
    role: String,
    pub feedback: Option<crate::memory::Memory>,
    pub enabled: bool,
    pub sound: bool,
    pub quiet: bool,
}

impl Journal {
    pub fn open(path: &Path, role: &str) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_millis(80))?;
        db.execute_batch("PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS options(role TEXT PRIMARY KEY, enabled INT, sound INT, quiet INT);
            CREATE TABLE IF NOT EXISTS desktop(singleton INTEGER PRIMARY KEY CHECK(singleton=1),role TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS gap(role TEXT,project TEXT,request TEXT,intent TEXT,reason TEXT,version TEXT,stamp INTEGER,
            PRIMARY KEY(role,project,request)) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS recent ON gap(role,stamp);")?;
        db.execute("INSERT OR IGNORE INTO options VALUES(?,0,0,0)", [role])?;
        let (enabled, sound, quiet) = db.query_row(
            "SELECT enabled,sound,quiet FROM options WHERE role=?",
            [role],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(Self {
            db,
            role: role.into(),
            feedback: None,
            enabled,
            sound,
            quiet,
        })
    }
    pub fn configure(&mut self, enabled: bool, sound: bool, quiet: bool) -> Result<()> {
        self.db.execute(
            "UPDATE options SET enabled=?,sound=?,quiet=? WHERE role=?",
            params![enabled, sound, quiet, self.role],
        )?;
        self.enabled = enabled;
        self.sound = sound;
        self.quiet = quiet;
        Ok(())
    }
    pub fn selected(&self) -> Result<String> {
        Ok(self.db.query_row(
            "SELECT COALESCE((SELECT role FROM desktop WHERE singleton=1),'whale')",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn select(&mut self, role: &str) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("INSERT INTO options VALUES(?,0,?,?) ON CONFLICT(role) DO UPDATE SET sound=excluded.sound,quiet=excluded.quiet",params![role,self.sound,self.quiet])?;
        let enabled = tx.query_row("SELECT enabled FROM options WHERE role=?", [role], |r| {
            r.get::<_, bool>(0)
        })?;
        tx.execute("INSERT OR REPLACE INTO desktop VALUES(1,?)", [role])?;
        tx.commit()?;
        self.role = role.into();
        self.enabled = enabled;
        Ok(())
    }
    pub fn clear(&self) -> Result<()> {
        self.db
            .execute("DELETE FROM gap WHERE role=?", [&self.role])?;
        Ok(())
    }
    fn status(&self, project: &str, intent: &str) -> Option<String> {
        let m = self.feedback.as_ref()?;
        let scope =
            crate::memory::scope(&self.role, if project == "local" { "" } else { project }).ok()?;
        if crate::forge::available(m, &scope, intent) {
            return Some("已验证".into());
        }
        m.db.query_row(
            "SELECT state FROM lesson WHERE scope=? AND key=?",
            params![scope, intent],
            |r| r.get(0),
        )
        .ok()
    }
    pub fn record(&mut self, p: &Packet, now: i64) -> Result<bool> {
        let Packet::Gap {
            project,
            request,
            intent,
            reason,
            version,
            ..
        } = p
        else {
            return Ok(false);
        };
        let why = match reason {
            Reason::MissingTool => "缺工具",
            Reason::MissingAction => "缺动作",
            _ => return Ok(false),
        };
        if !self.enabled {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        tx.execute(
            "DELETE FROM gap WHERE role=? AND stamp<?",
            params![self.role, now - WEEK],
        )?;
        let added = tx.execute(
            "INSERT OR IGNORE INTO gap VALUES(?,?,?,?,?,?,?)",
            params![self.role, project, request, intent, why, version, now],
        )?;
        let count:i64=tx.query_row("SELECT count(*) FROM gap WHERE role=? AND project=? AND intent=? AND reason=? AND version=? AND stamp>=?",
            params![self.role,project,intent,why,version,now-WEEK],|r|r.get(0))?;
        tx.commit()?;
        Ok(added == 1 && count == 3 && self.status(project, intent).is_none())
    }
    pub fn list(&self, now: i64) -> Result<Vec<String>> {
        // Refreshing a visible panel should not take a write lock on each poll.
        if self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM gap WHERE role=? AND stamp<?)",
            params![self.role, now - WEEK],
            |r| r.get::<_, bool>(0),
        )? {
            self.db.execute(
                "DELETE FROM gap WHERE role=? AND stamp<?",
                params![self.role, now - WEEK],
            )?;
        }
        let mut stmt=self.db.prepare("SELECT project,intent,reason,version,count(*) FROM gap WHERE role=? AND stamp>=? GROUP BY project,intent,reason,version ORDER BY count(*) DESC,max(stamp) DESC LIMIT 32")?;
        let result = stmt
            .query_map(params![self.role, now - WEEK], |r| {
                let n: i64 = r.get(4)?;
                Ok(format!(
                    "{}{} · {} · {}  v{} · {} 次 · {}",
                    match self
                        .status(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?)
                        .as_deref()
                    {
                        Some("已拒绝") => "暂不需要 · ",
                        Some("已验证") => "可复用 · ",
                        Some(_) => "待开发 · ",
                        None if n >= 3 => "建议学习 · ",
                        None => "",
                    },
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(3)?,
                    n,
                    "近七天"
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dismissed_gap_does_not_nag() -> Result<()> {
        let path = Path::new(":memory:");
        let mut j = Journal::open(path, "whale")?;
        j.configure(true, false, false)?;
        let mut m = crate::memory::Memory::open(path, "whale/demo")?;
        m.feedback("image.dimensions", None, &[])?;
        j.feedback = Some(m);
        for id in 1..=3 {
            let packet = include_str!("../tests/fixtures/gaps.jsonl")
                .lines()
                .next()
                .unwrap()
                .replace("req-1", &format!("req-{id}"));
            assert!(!j.record(&Packet::parse(packet.as_bytes())?, 10)?);
        }
        assert!(j.list(10)?[0].contains("暂不需要"));
        j.feedback
            .as_mut()
            .unwrap()
            .feedback("image.dimensions", Some("读尺寸"), &[])?;
        assert!(j.list(10)?[0].contains("可复用"));
        j.feedback.as_mut().unwrap().unlearn("image.dimensions")?;
        assert!(j.list(10)?[0].contains("建议学习"));
        Ok(())
    }
    #[test]
    fn classification() -> Result<()> {
        let mut j = Journal::open(Path::new(":memory:"), "whale")?;
        let sample = include_str!("../tests/fixtures/gaps.jsonl");
        let a = sample.lines().next().unwrap();
        let send =
            |j: &mut Journal, line: &str| j.record(&Packet::parse(line.as_bytes()).unwrap(), 10);
        assert!(!send(&mut j, a)?);
        assert!(j.list(10)?.is_empty());
        j.configure(true, false, false)?;
        for line in sample.lines() {
            assert!(!send(&mut j, line)?);
        }
        for _ in 0..100 {
            assert!(!send(&mut j, a)?);
        }
        let groups = j.list(10)?;
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().all(|s| s.contains("1 次")));
        for i in 2..=5 {
            assert_eq!(
                send(&mut j, &a.replace("req-1", &format!("extra{i}")))?,
                i == 3
            );
        }
        assert!(!send(&mut j, &a.replace("demo", "other"))?);
        assert!(!send(
            &mut j,
            &a.replace("req-1", "v2").replace("0.1", "0.2")
        )?);
        assert_eq!(j.list(10)?.len(), 4);
        assert!(j.list(11 + WEEK)?.is_empty());
        Ok(())
    }
}

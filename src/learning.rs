//! The queue is a projection of pending lessons. No code is executed by this module.
use crate::memory::{Memory, now};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
pub const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS lesson(
 id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, key TEXT NOT NULL,
 question TEXT NOT NULL, answer TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('待开发','已验证','已拒绝')),
 stamp INTEGER NOT NULL, UNIQUE(scope,key));
CREATE INDEX IF NOT EXISTS lessons_recent ON lesson(scope,stamp DESC);
CREATE TABLE IF NOT EXISTS basis(
 lesson INTEGER REFERENCES lesson(id) ON DELETE CASCADE,
 note INTEGER REFERENCES note(id) ON DELETE CASCADE,
 PRIMARY KEY(lesson,note)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS depends_on ON basis(note);
CREATE TRIGGER IF NOT EXISTS invalidate_method BEFORE DELETE ON note
 BEGIN DELETE FROM lesson WHERE id IN(SELECT lesson FROM basis WHERE note=OLD.id); END;";
#[derive(Debug)]
pub struct Lesson {
    pub question: String,
    pub answer: String,
    pub state: String,
}
pub(crate) fn key(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['?', '？', '。'])
        .trim()
        .to_owned()
}
fn lesson(r: &rusqlite::Row<'_>) -> rusqlite::Result<Lesson> {
    Ok(Lesson {
        question: r.get(0)?,
        answer: r.get(1)?,
        state: r.get(2)?,
    })
}
impl Memory {
    pub fn feedback(
        &mut self,
        question: &str,
        solution: Option<&str>,
        basis: &[i64],
    ) -> Result<()> {
        let normalized = key(question);
        ensure!(
            !normalized.is_empty() && question.encode_utf16().count() <= 512,
            "请提供 1–512 字的请求或能力代号"
        );
        let answer = solution.unwrap_or_default().trim();
        ensure!(
            answer.encode_utf16().count() <= 4096,
            "请将方法精简至 4096 字以内"
        );
        let state = match solution {
            None => "已拒绝",
            Some(_) if answer.is_empty() => "待开发",
            _ => "已验证",
        };
        let tx = self.db.transaction()?;
        tx.execute(
            "DELETE FROM lesson WHERE scope=? AND key=?",
            params![self.scope, normalized],
        )?;
        tx.execute(
            "INSERT INTO lesson(scope,key,question,answer,state,stamp) VALUES(?,?,?,?,?,?)",
            params![
                self.scope,
                normalized,
                question.trim(),
                answer,
                state,
                now()
            ],
        )?;
        let id = tx.last_insert_rowid();
        for source in basis {
            if *source <= 0 {
                continue;
            }
            ensure!(
                tx.execute(
                    "INSERT OR IGNORE INTO basis SELECT ?,id FROM note WHERE id=? AND scope=?",
                    params![id, source, self.scope]
                )? == 1,
                "引用资料有变化，请重新确认"
            );
        }
        tx.commit()?;
        Ok(())
    }
    pub fn lookup(&self, question: &str) -> Result<Option<Lesson>> {
        Ok(self
            .db
            .query_row(
                "SELECT question,answer,state FROM lesson WHERE scope=? AND key=?",
                params![self.scope, key(question)],
                lesson,
            )
            .optional()?)
    }
    pub fn sources(&self, q: &str) -> Result<Vec<i64>> {
        let mut stmt = self.db.prepare(
            "SELECT b.note FROM basis b JOIN lesson l ON l.id=b.lesson WHERE l.scope=? AND l.key=?",
        )?;
        Ok(stmt
            .query_map(params![self.scope, key(q)], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn lessons(&self) -> Result<Vec<Lesson>> {
        let mut stmt=self.db.prepare("SELECT question,answer,state FROM lesson WHERE scope=? ORDER BY state='待开发' DESC,stamp DESC,id DESC LIMIT 200")?;
        Ok(stmt
            .query_map([&self.scope], lesson)?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn unlearn(&self, question: &str) -> Result<()> {
        ensure!(
            self.db.execute(
                "DELETE FROM lesson WHERE scope=? AND key=?",
                params![self.scope, key(question)]
            )? == 1,
            "没有这条学习记录"
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feedback_reuse_reject_cascade_and_restart() -> Result<()> {
        let path = std::env::temp_dir().join(format!(
            "pet-method-{}-{}.sqlite",
            std::process::id(),
            now()
        ));
        let mut m = Memory::open(&path, "whale/A")?;
        let n = m.save("偏好", "发布目录测试", None)?;
        m.feedback("如何 发布？", Some("检查发布目录"), &[n])?;
        m.feedback("pet.bow", Some(""), &[n])?;
        m.feedback("拒绝", None, &[])?;
        drop(m);
        let mut m = Memory::open(&path, "whale/A")?;
        assert_eq!(m.lookup(" 如何  发布?")?.unwrap().answer, "检查发布目录");
        assert_eq!(m.lookup("拒绝")?.unwrap().state, "已拒绝");
        assert_eq!(m.lessons()?[0].state, "待开发");
        for scope in ["maple/A", "whale/B", "whale"] {
            let mut other = Memory::open(&path, scope)?;
            assert!(other.lessons()?.is_empty());
            assert!(other.feedback("越界", Some("x"), &[n]).is_err());
        }
        m.save("事实", "已替代", Some(n))?;
        assert!(m.lookup("如何 发布")?.is_none() && m.lookup("pet.bow")?.is_none());
        m.unlearn("拒绝")?;
        m.feedback("再次", Some("本地方案"), &[])?;
        m.feedback("再次", None, &[])?;
        assert!(m.lookup("再次")?.unwrap().answer.is_empty());
        m.clear()?;
        assert!(m.lessons()?.is_empty());
        drop(m);
        std::fs::remove_file(path)?;
        Ok(())
    }
}

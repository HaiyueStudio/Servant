use crate::links;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const MAX_LINE: usize = 32768;
pub fn code(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".:_-".contains(&c))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Failed,
    Tool,
    Blocked,
    Completed,
    Running,
    Ended,
    Cancelled,
}
impl State {
    pub fn title(self) -> &'static str {
        match self {
            Self::Waiting => "等待确认",
            Self::Failed => "执行失败",
            Self::Blocked => "遇到阻塞",
            Self::Completed => "任务完成",
            Self::Running => "执行中",
            Self::Tool => "调用工具",
            Self::Ended => "本轮结束",
            Self::Cancelled => "已取消",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub session: String,
    pub turn: String,
    pub state: State,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    MissingTool,
    MissingAction,
    MissingInput,
    Denied,
    Cancelled,
    Transient,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "source", rename_all = "lowercase", deny_unknown_fields)]
pub enum Packet {
    Harness {
        v: u8,
        seq: u64,
        project: String,
        rows: Vec<Row>,
        show: Option<crate::presentation::Action>,
        until: Option<u64>,
    },
    Studio {
        v: u8,
        seq: u64,
        project: String,
        connected: bool,
        rows: Vec<Row>,
        notices: Vec<String>,
    },
    Codex {
        v: u8,
        session: String,
        turn: String,
        state: State,
    },
    Gap {
        v: u8,
        project: String,
        request: String,
        intent: String,
        reason: Reason,
        version: String,
    },
}

impl Packet {
    pub fn parse(line: &[u8]) -> Result<Self> {
        ensure!(line.len() <= MAX_LINE, "oversized");
        let event: Self = serde_json::from_slice(line)?;
        match &event {
            Self::Harness {
                v,
                seq,
                project,
                rows,
                show,
                until,
            } => {
                ensure!(show.is_some() == until.is_some());
                ensure!(*v == 1 && *seq > 0 && code(project) && rows.len() <= 32);
                let mut ids = HashSet::new();
                for row in rows {
                    ensure!(
                        code(&row.id)
                            && code(&row.turn)
                            && code(&row.session)
                            && ids.insert(&row.id)
                            && matches!(
                                row.state,
                                State::Waiting
                                    | State::Tool
                                    | State::Running
                                    | State::Failed
                                    | State::Ended
                                    | State::Cancelled
                            )
                    );
                }
                if let Some(a) = show {
                    a.validate()?;
                }
            }
            Self::Studio {
                v,
                seq,
                project,
                connected,
                rows,
                notices,
            } => {
                ensure!(
                    *v == 1 && *seq > 0 && code(project) && rows.len() <= 64 && notices.len() <= 64
                );
                ensure!(*connected || (rows.is_empty() && notices.is_empty()));
                let mut ids = HashSet::new();
                for r in rows {
                    ensure!(code(&r.id) && code(&r.session) && code(&r.turn) && ids.insert(&r.id));
                }
                ensure!(notices.iter().all(|x| ids.contains(x)));
            }
            Self::Codex {
                v,
                session,
                turn,
                state,
            } => {
                ensure!(
                    *v == 1
                        && links::valid_session(session)
                        && code(turn)
                        && matches!(
                            state,
                            State::Waiting
                                | State::Running
                                | State::Tool
                                | State::Ended
                                | State::Cancelled
                        )
                );
            }
            Self::Gap {
                v,
                project,
                request,
                intent,
                version,
                ..
            } => {
                ensure!(
                    *v == 1
                        && code(project)
                        && code(request)
                        && code(version)
                        && code(intent)
                        && intent.len() <= 64
                        && intent.split('.').count() >= 2
                        && intent.split('.').all(|part| !part.is_empty()
                            && part.bytes().all(|c| c.is_ascii_lowercase()
                                || c == b'-'
                                || c.is_ascii_digit()))
                );
            }
        }
        Ok(event)
    }
}

#[derive(Default)]
struct Studio {
    seq: u64,
    project: String,
    online: bool,
    rows: Vec<Row>,
    celebrated: HashSet<String>,
}
#[derive(Default)]
pub struct Tasks {
    studio: HashMap<usize, Studio>,
    harness: HashMap<usize, Studio>,
    codex: Vec<(Row, Instant)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub harness: bool,
    pub peer: Option<usize>,
    pub project: String,
    pub row: Row,
}
impl Target {
    pub fn label(&self) -> String {
        let r = &self.row;
        if self.peer.is_none() {
            return format!(
                "{}  ·  Codex  ·  {} / {}",
                r.state.title(),
                short(&r.session),
                short(&r.turn)
            );
        }
        format!(
            "{}  ·  {}  {}  ·  {} / {} / {}",
            r.state.title(),
            if self.harness { "Harness" } else { "AIStudio" },
            short(&self.project),
            short(&r.session),
            short(&r.turn),
            short(&r.id)
        )
    }
}
fn short(s: &str) -> &str {
    &s[s.len().saturating_sub(10)..]
}

impl Tasks {
    pub fn clear_studio(&mut self) {
        self.studio.clear();
    }
    pub fn disconnect(&mut self, peer: usize) {
        self.studio.remove(&peer);
        self.harness.remove(&peer);
    }
    pub fn harness_online(&self) -> bool {
        !self.harness.is_empty()
    }
    pub fn harness_peer(&self, peer: usize) -> bool {
        self.harness.contains_key(&peer)
    }
    pub fn accept_harness(
        &mut self,
        peer: usize,
        seq: u64,
        project: String,
        rows: Vec<Row>,
    ) -> bool {
        if self.studio.contains_key(&peer) {
            return false;
        }
        let s = self.harness.entry(peer).or_default();
        if seq <= s.seq || (s.online && s.project != project) {
            return false;
        }
        s.seq = seq;
        s.project = project;
        s.rows = rows;
        s.online = true;
        true
    }
    pub fn online(&self) -> bool {
        self.studio.values().any(|s| s.online)
    }
    pub fn editing(&self) -> bool {
        // Bound a lost PostToolUse without interpreting the user's prompt.
        self.codex
            .iter()
            .any(|(r, t)| r.state == State::Tool && t.elapsed() < Duration::from_secs(30))
    }
    pub fn busy(&self) -> bool {
        let working =
            |row: &Row| matches!(row.state, State::Running | State::Tool | State::Waiting);
        self.studio
            .values()
            .chain(self.harness.values())
            .any(|s| s.online && s.rows.iter().any(working))
            || self
                .codex
                .iter()
                .any(|(row, at)| at.elapsed() < Duration::from_secs(1800) && working(row))
    }
    pub fn list(&self) -> Vec<Target> {
        let mut list = Vec::new();
        for (&peer, s) in self.studio.iter().chain(&self.harness) {
            if s.online {
                for row in &s.rows {
                    list.push(Target {
                        harness: self.harness_peer(peer),
                        peer: Some(peer),
                        project: s.project.clone(),
                        row: row.clone(),
                    });
                }
            }
        }
        for (row, at) in &self.codex {
            if at.elapsed() < Duration::from_secs(1800) {
                list.push(Target {
                    harness: false,
                    peer: None,
                    project: "本地".into(),
                    row: row.clone(),
                });
            }
        }
        list.sort_by(|a, b| {
            (a.row.state, &a.project, &a.row.id).cmp(&(b.row.state, &b.project, &b.row.id))
        });
        list
    }
    /// A completion is eligible only after a baseline, with an explicit host notice.
    pub fn update(&mut self, peer: usize, p: Packet) -> bool {
        if self.harness_peer(peer) {
            return false;
        }
        match p {
            Packet::Studio {
                seq,
                project,
                connected,
                rows,
                notices,
                ..
            } => {
                let s = self.studio.entry(peer).or_default();
                if seq <= s.seq {
                    return false;
                }
                let baseline = !s.online || !connected || project != s.project;
                if baseline {
                    s.celebrated.clear();
                }
                let mut signal = false;
                for r in &rows {
                    if r.state != State::Completed {
                        continue;
                    }
                    let key = format!("{}/{}/{}", r.id, r.session, r.turn);
                    if baseline || notices.contains(&r.id) {
                        if s.celebrated.len() >= 4096 {
                            continue;
                        } // fail silent until the next baseline
                        if s.celebrated.insert(key) && !baseline {
                            signal = true;
                        }
                    }
                }
                s.seq = seq;
                s.project = project;
                s.online = connected;
                s.rows = rows;
                signal
            }
            Packet::Codex {
                session,
                turn,
                state,
                ..
            } => {
                if let Some(i) = self
                    .codex
                    .iter()
                    .position(|(r, _)| r.session == session && r.turn == turn)
                {
                    let old = self.codex[i].0.state;
                    if old == State::Cancelled || old == State::Ended && state != State::Cancelled {
                        return false;
                    }
                    self.codex.remove(i);
                }
                self.codex.insert(
                    0,
                    (
                        Row {
                            id: turn.clone(),
                            session,
                            turn,
                            state,
                        },
                        Instant::now(),
                    ),
                );
                self.codex.truncate(64);
                false
            }
            Packet::Harness { .. } | Packet::Gap { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn harness_cannot_report_completion_or_escalate() -> Result<()> {
        let row = serde_json::json!({"id":"task","session":"s","turn":"1","state":"running"});
        let good = serde_json::json!({"source":"harness","v":1,"seq":1,"project":"demo","rows":[row],"show":{"tool":"wave"},"until":1});
        let parse = |value: &serde_json::Value| Packet::parse(value.to_string().as_bytes());
        let mut t = Tasks::default();
        if let Packet::Harness {
            seq, project, rows, ..
        } = parse(&good)?
        {
            assert!(t.accept_harness(1, seq, project.clone(), rows.clone()));
            assert!(!t.accept_harness(1, seq, project, rows));
        } else {
            unreachable!()
        }
        assert!(t.harness_online() && !t.online() && t.list()[0].harness);
        for bad in [
            serde_json::json!({"tool":"wave","completed":true}),
            serde_json::json!({"tool":"memory.read"}),
            serde_json::json!({"tool":"computer.click"}),
            serde_json::json!({"tool":"say","text":"a\\nb","state":"completed"}),
            serde_json::json!({"tool":"point","direction":"right","x":3}),
        ] {
            let mut frame = good.clone();
            frame["show"] = bad;
            assert!(parse(&frame).is_err());
        }
        let mut success = good.clone();
        success["rows"][0]["state"] = "completed".into();
        assert!(parse(&success).is_err());
        success = good.clone();
        success["v"] = 2.into();
        assert!(parse(&success).is_err());
        t.disconnect(1);
        assert!(t.list().is_empty());
        Ok(())
    }
    #[test]
    fn replay_and_withdraw() -> Result<()> {
        let inputs: Vec<_> = include_str!("../tests/fixtures/studio.jsonl")
            .lines()
            .collect();
        let mut t = Tasks::default();
        let frame = |n: usize| Packet::parse(inputs[n].as_bytes()).unwrap();
        assert!(!t.update(0, frame(0)));
        assert!(!t.update(0, frame(1)));
        assert_eq!(t.list().len(), 3);
        assert!(t.update(0, frame(2)));
        assert_eq!(t.list()[0].row.state, State::Waiting);
        assert!(t.busy());
        for _ in 0..100 {
            assert!(!t.update(0, frame(2)));
            assert!(!t.update(0, frame(1)));
        }
        assert!(!t.update(0, frame(3)));
        assert_eq!(t.list()[0].row.state, State::Failed);
        t.update(0, frame(4));
        assert_eq!(t.list().len(), 1);
        t.update(0, frame(5));
        assert!(!t.online() && t.list().is_empty());
        assert!(!t.busy());
        t.disconnect(0);
        assert!(!t.update(0, frame(2)));
        Ok(())
    }
    #[test]
    fn reject_bad_messages() {
        let good = include_str!("../tests/fixtures/studio.jsonl")
            .lines()
            .next()
            .unwrap();
        for bad in [
            good.replace("studio", "forged"),
            good.replace("old", "../file"),
            good.replace("\"v\":1", "\"v\":2"),
            good.replace("\"seq\"", "\"prompt\":\"abc\",\"seq\""),
            "a".repeat(MAX_LINE + 1),
        ] {
            assert!(Packet::parse(bad.as_bytes()).is_err());
        }
    }
}

use crate::{pipe, tasks::Packet};
use anyhow::{Result, ensure};
#[cfg(test)]
use serde::Deserialize;
use std::io::Read;

#[cfg(test)]
use crate::tasks::State;
#[cfg(test)]
#[derive(Deserialize)]
struct Event {
    hook_event_name: String,
    session_id: String,
    turn_id: String,
    #[serde(default)]
    tool_name: Option<String>,
}
#[cfg(test)]
fn convert(raw: &[u8]) -> Result<Packet> {
    let e: Event = serde_json::from_slice(raw)?;
    let state = match e.hook_event_name.as_str() {
        "PreToolUse"
            if matches!(
                e.tool_name.as_deref(),
                Some("apply_patch" | "Edit" | "Write" | "MultiEdit")
            ) =>
        {
            State::Tool
        }
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => State::Running,
        "PermissionRequest" => State::Waiting,
        "Stop" => State::Ended,
        "Interrupt" => State::Cancelled,
        _ => anyhow::bail!("unsupported event"),
    };
    let p = Packet::Codex {
        v: 1,
        session: e.session_id,
        turn: e.turn_id,
        state,
    };
    Packet::parse(&serde_json::to_vec(&p)?)
}

pub fn gap() -> Result<()> {
    let limit = crate::tasks::MAX_LINE;
    let mut raw = Vec::new();
    std::io::stdin()
        .take(limit as u64 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= limit);
    let p = Packet::parse(&raw)?;
    ensure!(matches!(p, Packet::Gap { .. }));
    pipe::send(&pipe::home()?, &serde_json::to_vec(&p)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_signal_has_no_input_and_expires_on_stop() -> Result<()> {
        let mut t = crate::tasks::Tasks::default();
        for (event, expected) in [
            ("PreToolUse", true),
            ("PostToolUse", false),
            ("PreToolUse", true),
            ("Stop", false),
            ("PreToolUse", false),
        ] {
            let msg = serde_json::json!({"session_id":"019abcd0-0001-0002-0003-012345678910","turn_id":"abc","hook_event_name":event,"tool_name":"apply_patch","tool_input":"secret"});
            let packet = convert(&serde_json::to_vec(&msg)?)?;
            let wire = serde_json::to_string(&packet)?;
            assert!(!wire.contains("secret") && !wire.contains("apply_patch"));
            t.update(4, packet);
            assert_eq!(t.editing(), expected);
        }
        Ok(())
    }
    #[test]
    fn minimize_and_map() -> Result<()> {
        let mut t = crate::tasks::Tasks::default();
        for (i, line) in include_str!("../tests/fixtures/codex.jsonl")
            .lines()
            .enumerate()
        {
            let p = convert(line.as_bytes())?;
            let out = serde_json::to_string(&p)?;
            assert!(!out.contains("DO_NOT_FORWARD") && !out.contains("private-workspace"));
            assert!(!t.update(i, p));
            if i == 2 {
                assert_eq!(t.list()[0].row.state, State::Waiting)
            }
        }
        assert_eq!(t.list()[0].row.state, State::Ended);
        assert_eq!(t.list()[1].row.state, State::Cancelled);
        Ok(())
    }
}

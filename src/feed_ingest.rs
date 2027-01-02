//! The host alone authenticates Hook input, deduplicates turns and commits progress.
use crate::feed_scope::{self, grant, hash, record};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use std::{env, io::Read, path::PathBuf};

#[derive(Deserialize)]
struct Hook {
    cwd: PathBuf,
    session_id: String,
    turn_id: String,
    hook_event_name: String,
    #[serde(default)]
    tool_name: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
}
pub(super) fn ingest(db: &mut Connection, s: &str, epoch: &str) -> Result<()> {
    let here = env::current_dir()?;
    let (root, id) = grant(db, s, epoch, "source.codex")?;
    ensure!(feed_scope::matches(&root, &id, &here));
    let mut buf = Vec::new();
    std::io::stdin().take(1048577).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 1048576);
    let h: Hook = serde_json::from_slice(&buf)?;
    ensure!(
        feed_scope::matches(&root, &id, &h.cwd) && here.canonicalize()? == h.cwd.canonicalize()?
    );
    let child = h.agent_id.as_deref().unwrap_or("");
    ensure!(
        crate::feed_db::plain(&h.session_id, 128)
            && crate::feed_db::plain(&h.turn_id, 128)
            && (child.is_empty() || crate::feed_db::plain(child, 128))
    );
    let k = hash(s, &[&h.session_id, child]);
    let turn = hash(s, &[&k, &h.turn_id]);
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    grant(&tx, s, epoch, "source.codex")?;
    let prev = tx
        .query_row(
            "SELECT turn,stage FROM events WHERE s=? AND k=?",
            [s, &k],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let stage = match h.hook_event_name.as_str() {
        "UserPromptSubmit" | "TurnStarted" => {
            ensure!(tx.execute("INSERT OR IGNORE INTO seen VALUES(?,?)", [s, &turn])? == 1);
            "running"
        }
        event => {
            let (t, old) = prev.as_ref().context("没有匹配的活动轮次")?;
            ensure!(
                t == &turn && !matches!(old.as_str(), "ended" | "failed" | "cancelled" | "expired")
            );
            match event {
                "PreToolUse"
                    if matches!(
                        h.tool_name.as_deref(),
                        Some("apply_patch" | "Edit" | "Write" | "MultiEdit")
                    ) =>
                {
                    "editing"
                }
                "PreToolUse" | "PostToolUse" | "ApprovalResolved" => "running",
                "PermissionRequest" => "approval",
                "InputRequested" => "input",
                "Stop" => "ended",
                "Interrupt" => "cancelled",
                "TurnFailed" => "failed",
                _ => anyhow::bail!("不支持的进度事件"),
            }
        }
    };
    record(&tx, s, &k, &turn, stage)?;
    tx.commit()?;
    Ok(())
}

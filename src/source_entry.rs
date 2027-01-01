//! Independent first-party work.feed providers. No project enumeration or transcript access.
mod feed_scope;
#[allow(dead_code)]
mod protocol;
mod service;
use anyhow::{Context, Result, ensure};
use feed_scope::{grant, hash, record};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    io::Read,
    path::{Path, PathBuf},
};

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
fn ingest(db: &mut Connection, s: &str, epoch: &str) -> Result<()> {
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
        feed_scope::plain(&h.session_id, 128)
            && feed_scope::plain(&h.turn_id, 128)
            && (child.is_empty() || feed_scope::plain(child, 128))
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
fn poll(db: &mut Connection, s: &str, epoch: &str, id: &str, p: &Value) -> Result<Value> {
    ensure!(
        p.as_object()
            .is_some_and(|o| o.len() == 1 && o.contains_key("cursor"))
    );
    let baseline = p["cursor"].is_null();
    let cursor = if baseline {
        0
    } else {
        p["cursor"].as_str().context("cursor")?.parse::<i64>()?
    };
    ensure!(cursor >= 0);
    let tx = db.transaction()?;
    grant(&tx, s, epoch, id)?;
    let mut next = cursor;
    let mut items = Vec::new();
    let source = if id == "source.codex" {
        "Codex"
    } else {
        "AIStudio"
    };
    let mut q =
        tx.prepare("SELECT n,k,stage FROM events WHERE s=? AND n>? ORDER BY n LIMIT 257")?;
    let mut rows = q.query(params![s, cursor])?;
    while let Some(row) = rows.next()? {
        if items.len() == 256 {
            ensure!(!baseline, "基线过大");
            break;
        }
        next = row.get(0)?;
        let k: String = row.get(1)?;
        let stage: String = row.get(2)?;
        let (state, step) = match stage.as_str() {
            "approval" | "waiting" => ("actionable", "等待你的审批"),
            "input" => ("actionable", "需要补充信息"),
            "blocked" => ("actionable", "遇到阻塞，请回到来源检查"),
            "failed" => ("actionable", "本轮执行失败，请检查"),
            "cancelled" => ("withdrawn", "本轮已中断"),
            "ended" => ("done", "本轮已结束，项目进度待核实"),
            "completed" => ("done", "任务已完成"),
            "editing" | "tool" => ("waiting", "正在使用工具"),
            "running" => ("waiting", "执行中"),
            _ => ("unknown", "状态过期，等待新进度"),
        };
        items.push(json!({"key":k,"revision":next,"state":state,"title":format!("{source} · {}",&k[..6]),"next":step,"evidence":[format!("event-{next}")]}));
    }
    Ok(json!({"baseline":baseline,"items":items,"next_cursor":next.to_string()}))
}
fn main() -> Result<()> {
    let exe = env::current_exe()?;
    let name = exe.file_name().unwrap().to_str().unwrap();
    let codex = name == "source-codex.exe";
    ensure!(codex || name == "source-studio.exe");
    let id = if codex {
        "source.codex"
    } else {
        "source.studio"
    };
    let permissions = if codex {
        json!(["codex.progress.read"])
    } else {
        json!(["studio.progress.read"])
    };
    let m = json!({"manifest_version":1,"id":id,"version":"1.0.0","target":"x86_64-pc-windows-msvc","entry":name,"args":["--stdio"],"protocol":{"min":1,"max":1},"provides":[{"name":"work.feed","major":1,"method":"feed.poll"}],"requires":[],"permissions":permissions,"activation":"on_demand","state_schema":1});
    if matches!(
        env::args().nth(1).as_deref(),
        Some("--describe" | "--version")
    ) {
        return service::serve_manifest(m, false, |_| unreachable!(), || {});
    }
    let s = env::var("HY_SCOPE")?;
    let epoch = env::var("HY_EPOCH")?;
    let mut db = feed_scope::open(Path::new(&env::var_os("HY_STORE").context("无授权")?))?;
    if codex && env::args().nth(1).as_deref() == Some("--event") {
        return ingest(&mut db, &s, &epoch);
    }
    service::serve_manifest(m, false, |p| poll(&mut db, &s, &epoch, id, p), || {})
}

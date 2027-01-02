//! Independent first-party work.feed providers. No project enumeration or transcript access.
#[allow(dead_code)]
mod protocol;
mod service;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::env;

// Only opaque event keys, revisions and normalized stages cross the process boundary.
fn poll(id: &str, p: &Value) -> Result<Value> {
    let baseline = p["cursor"].is_null();
    let mut next = if baseline {
        0
    } else {
        p["cursor"].as_str().context("cursor")?.parse::<i64>()?
    };
    let mut items = Vec::new();
    let source = if id == "source.codex" {
        "Codex"
    } else {
        "AIStudio"
    };
    let events = p["events"].as_array().context("missing progress page")?;
    ensure!(events.len() <= 256);
    for event in events {
        let rev = event["n"].as_i64().context("revision")?;
        let k = event["key"].as_str().context("key")?;
        ensure!(rev > next && k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit()));
        next = rev;
        let stage = event["stage"].as_str().context("stage")?;
        let (state, step) = match stage {
            "stale-approval" | "stale-waiting" => ("unknown", "进度过期，上次等待审批"),
            "stale-input" => ("unknown", "进度过期，上次等待补充信息"),
            "stale-blocked" => ("unknown", "进度过期，上次遇到阻塞"),
            "stale-running" | "stale-editing" | "stale-tool" => {
                ("unknown", "进度过期，上次仍在执行")
            }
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
    let m = json!({"manifest_version":1,"id":id,"version":"1.1.0","target":"x86_64-pc-windows-msvc","entry":name,"args":["--stdio"],"protocol":{"min":1,"max":1},"provides":[{"name":"work.feed","major":1,"method":"feed.poll"}],"requires":[],"permissions":permissions,"activation":"on_demand","state_schema":1});
    if matches!(
        env::args().nth(1).as_deref(),
        Some("--describe" | "--version")
    ) {
        return service::serve_manifest(m, false, |_| unreachable!(), || {});
    }
    service::serve_manifest(m, false, |p| poll(id, p), || {})
}

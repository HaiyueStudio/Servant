mod protocol;
mod service;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
fn evaluate(v: &Value) -> Result<Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        key: String,
        revision: u64,
        task_done: bool,
        review_ready: bool,
        withdrawn: bool,
    }
    let c: Case = serde_json::from_value(v.clone())?;
    ensure!(c.key.len() <= 64 && !c.key.is_empty() && c.revision > 0);
    let state = if c.withdrawn {
        "withdrawn"
    } else if c.task_done && c.review_ready {
        "actionable"
    } else {
        "waiting"
    };
    Ok(json!({"key":c.key,"revision":c.revision,"state":state}))
}
fn main() -> Result<()> {
    service::serve(false, evaluate, || {})
}

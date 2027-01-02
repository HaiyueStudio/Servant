//! Test-only provider for preflight failures and catch-up across versions.
#[path = "../src/protocol.rs"]
mod protocol;
#[path = "../src/service.rs"]
mod service;
use anyhow::Result;
use serde_json::{Value, json};
fn main() -> Result<()> {
    let m: Value = serde_json::from_slice(&std::fs::read(
        std::env::current_exe()?.with_file_name("plugin.json"),
    )?)?;
    let version = m["version"].clone();
    let mut fresh = false;
    let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/fixtures/h3-cases.json"))?;
    service::serve_manifest(
        m,
        false,
        move |p| {
            let c = &p["cursor"];
            if c.is_null() {
                fresh = true;
                return Ok(cases[0]["result"].clone());
            }
            if c == "c1" {
                return Ok(cases[1]["result"].clone());
            }
            if c == "c2" && !(version == "1.0.0" && fresh || version == "1.4.0")
                || (c == "c3" && version == "1.5.0")
            {
                let mut v = cases[2]["result"].clone();
                v["items"][0]["next"] = json!(if c == "c3" { "conflict" } else { "updated" });
                v["items"][0]["revision"] = json!(if version == "1.2.0" { 2 } else { 3 });
                return Ok(v);
            }
            Ok(json!({"baseline":false,"next_cursor":c,"items":[]}))
        },
        || {},
    )
}

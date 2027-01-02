//! Standalone SDK example. Requires only anyhow + serde_json, no host code.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
fn poll(p: &Value) -> Result<Value> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../tests/fixtures/h3-cases.json"))?;
    ensure!(
        p.as_object()
            .is_some_and(|o| o.len() == 1 && o.contains_key("cursor"))
    );
    if p["cursor"] == "c7" {
        return Ok(json!({"baseline":false,"next_cursor":"c7","items":[]}));
    }
    Ok(cases
        .iter()
        .find(|c| c["request_cursor"] == p["cursor"])
        .context("unknown cursor")?["result"]
        .clone())
}
fn main() -> Result<()> {
    let exe = std::env::current_exe()?;
    let path = exe.with_file_name("plugin.json");
    let m = if path.exists() {
        serde_json::from_slice(&std::fs::read(path)?)?
    } else {
        json!({"manifest_version":1,"id":"example.review","version":"1.0.0","target":"x86_64-pc-windows-msvc","entry":"example-feed.exe","args":["--stdio"],"protocol":{"min":1,"max":1},"provides":[{"name":"work.feed","major":1,"method":"feed.poll"}],"requires":[],"permissions":[],"activation":"on_demand","state_schema":1})
    };
    match std::env::args().nth(1).as_deref() {
        Some("--describe") => {
            println!("{m}");
            return Ok(());
        }
        Some("--version") => {
            println!("{}", m["version"].as_str().unwrap());
            return Ok(());
        }
        Some("--standalone") => {
            let v: Value = serde_json::from_slice(&std::fs::read(
                std::env::args().nth(3).context("--input")?,
            )?)?;
            println!(
                "{}",
                json!(
                    v.as_array()
                        .context("expected array")?
                        .iter()
                        .map(poll)
                        .collect::<Result<Vec<_>>>()?
                )
            );
            return Ok(());
        }
        Some("--stdio") => {}
        _ => anyhow::bail!("use --stdio, --standalone --input, --version or --describe"),
    }
    let mut ready = false;
    let mut expired = false;
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        ensure!(line.len() < 262144);
        let v: Value = serde_json::from_str(&line)?;
        let p = &v["params"];
        ensure!(v["jsonrpc"] == "2.0" && v["id"].is_string());
        let mut out = json!({"jsonrpc":"2.0","id":v["id"]});
        let method = v["method"].as_str().context("method")?;
        match method {
            "initialize" if !ready && p["protocol"] == 1 && p["grants"] == json!([]) => {
                ready = true;
                out["result"] = json!({"id":m["id"],"version":m["version"],"protocol":1,"services":["work.feed/v1"]});
            }
            "feed.poll" if ready && m["collector_input"] == true && p["batch"].is_object() => {
                out["result"] = p["batch"].clone();
            }
            "feed.poll" if ready && m["snapshot_pages"] == true => {
                if p["cursor"].is_null() {
                    let page = p["page"].as_u64().context("page")?;
                    ensure!(
                        page < 3
                            && if page == 0 {
                                p["snapshot"].is_null()
                            } else {
                                p["snapshot"] == "sample"
                            }
                    );
                    let items=(page*256..((page+1)*256).min(513)).map(|n|json!({"key":format!("item-{n}"),"revision":1,"title":format!("Item {n}"),"state":"actionable","next":"Review","evidence":[format!("ref-{n}")]})).collect::<Vec<_>>();
                    out["result"] = json!({"baseline":true,"next_cursor":if expired {"fresh"}else{"c7"},"snapshot":"sample","page":page,"more":page<2,"items":items});
                } else if p["cursor"] == "c7" {
                    expired = true;
                    out["error"] = json!({"code":-32003,"message":"expired"});
                } else {
                    let items = if p["cursor"] == "fresh" {
                        json!([{"key":"new","revision":1,"title":"New approval","state":"actionable","next":"Review","evidence":["ref-new"]}])
                    } else {
                        json!([])
                    };
                    out["result"] = json!({"baseline":false,"next_cursor":"live","items":items});
                }
            }
            "feed.poll" if ready => match poll(p) {
                Ok(v) => out["result"] = v,
                Err(_) => out["error"] = json!({"code":-32602,"message":"Invalid cursor"}),
            },
            "shutdown" => out["result"] = json!({}),
            _ => out["error"] = json!({"code":-32601,"message":"Unsupported method"}),
        }
        println!("{out}");
        std::io::stdout().flush()?;
        if method == "shutdown" {
            break;
        }
    }
    Ok(())
}

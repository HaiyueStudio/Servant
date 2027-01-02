#![windows_subsystem = "windows"]
mod activity;
mod appearance;
mod avatar;
mod bridge;
mod browser;
mod budget;
mod capability;
mod cast;
mod cast_qa;
mod chat;
mod computer;
mod conversation;
mod daily;
mod desktop;
mod extensions;
mod feed_db;
mod feed_package;
mod feed_scope;
mod feeds;
mod flows;
mod forge;
mod gaps;
mod gesture;
mod gpu;
mod hooks;
mod hya;
mod learning;
mod links;
mod markdown;
mod memory;
mod monitor;
mod motion;
mod package_files;
mod panel;
mod pipe;
mod plugins;
mod presentation;
mod protocol;
mod redraw;
mod roles;
mod runtime;
mod scale;
mod speech;
mod studio;
mod study;
mod tasks;
mod update;
mod wardrobe;
mod work;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--appearance") => {
            if let Err(e) = appearance::store::command() {
                eprintln!("形象管理失败 · {e:#}");
                std::process::exit(1)
            }
            return;
        }
        Some("--feed-import") => {
            if feeds::import().is_err() {
                eprintln!("工作来源导入失败，请核实本机授权、范围、序号及数据格式");
                std::process::exit(1);
            }
            return;
        }
        Some("--extension-test") => {
            if let Err(e) = extensions::probe() {
                // A GUI process can outlive the caller's diagnostic pipes.
                use std::io::Write;
                let _ = writeln!(std::io::stderr(), "{e:#}");
                std::process::exit(1)
            }
            return;
        }
        Some("--web-test") => {
            if let Err(e) = browser::check_browser() {
                eprintln!("{e:#}");
                std::process::exit(1)
            }
            return;
        }
        Some("--update-probe") => {
            if let Err(e) = update::profile().and_then(|()| desktop::run(false)) {
                eprintln!("update preflight failed: {e:#}");
                std::process::exit(1);
            }
            println!("READY {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("--forge-test") => {
            if let Err(e) = forge::verify() {
                eprintln!("{e:#}");
                std::process::exit(1)
            }
            return;
        }
        Some("--forge-worker") => {
            let mode = std::env::args()
                .nth(2)
                .and_then(|s| s.parse().ok())
                .unwrap_or(255);
            if let Err(e) = forge::worker(mode) {
                eprintln!("{e:#}");
                std::process::exit(1)
            }
            return;
        }
        Some(cmd @ ("--wasm-worker" | "--plugin-test")) => {
            let result = if cmd == "--wasm-worker" {
                plugins::worker()
            } else {
                plugins::verify()
            };
            if let Err(e) = result {
                eprintln!("{e:#}");
                std::process::exit(1)
            }
            return;
        }
        Some(cmd @ ("--make-moods" | "--check-pack")) => {
            let result = (|| -> anyhow::Result<()> {
                let mut args = std::env::args_os().skip(2);
                let (Some(first), Some(second)) = (args.next(), args.next()) else {
                    anyhow::bail!("expected two arguments")
                };
                if cmd == "--make-moods" {
                    studio::make(first.as_ref(), second.as_ref())
                } else {
                    studio::verify(first.as_ref(), &second.to_string_lossy())
                }
            })();
            if let Err(e) = result {
                eprintln!("{e:#}");
                std::process::exit(1)
            }
            return;
        }
        Some("--inspect-feed") => {
            let result = std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("需要插件目录"))
                .and_then(|p| feed_package::Package::inspect(std::path::Path::new(&p)));
            match result {
                Ok(p) => println!(
                    "{}",
                    serde_json::json!({"manifest":p.m,"package_sha256":p.digest})
                ),
                Err(e) => {
                    eprintln!("{e:#}");
                    std::process::exit(1)
                }
            }
            return;
        }
        Some("--codex-hook") => {
            // Notification only. No error, missing listener or malformed event may block Codex.
            let _ = feeds::hook();
            println!("{{}}");
            return;
        }
        Some("--report-gap") => {
            if hooks::gap().is_err() {
                eprintln!("Invalid event or Pet unavailable");
                std::process::exit(1)
            }
            return;
        }
        _ => {}
    }
    if std::env::args().nth(1).as_deref() == Some("--open-thread") {
        if let Err(e) = links::thread(&std::env::args().nth(2).unwrap_or_default()) {
            eprintln!("{e}");
            std::process::exit(1)
        }
        return;
    }
    if std::env::args().any(|s| s == "--prefill-test") {
        if let Err(e) = links::prefill_test() {
            eprintln!("{e}");
            std::process::exit(1)
        }
        println!("Windows accepted draft-only Codex URI");
        return;
    }
    let smoke = std::env::args().any(|s| s == "--smoke");
    if let Err(e) = desktop::run(smoke) {
        eprintln!("Pet: {e:#}");
        if !smoke
            && !std::env::args().any(|x| {
                matches!(
                    x.as_str(),
                    "--resume-qa"
                        | "--avatar-qa"
                        | "--web-test"
                        | "--speech-demo"
                        | "--speech-test"
                        | "--results-test"
                        | "--typing-demo"
                        | "--typing-test"
                        | "--daily-demo"
                        | "--daily-test"
                        | "--idle-bench"
                        | "--soak"
                        | "--lifecycle-test"
                        | "--interaction-test"
                )
            })
        {
            desktop::report(&format!("{e:#}"));
        }
        std::process::exit(1)
    }
}

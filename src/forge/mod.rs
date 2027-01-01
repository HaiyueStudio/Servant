mod check;
mod ui;
pub use ui::Workshop;
mod engine;
mod report;
mod store;
use crate::memory::Memory;
use anyhow::{Context, Result, ensure};
pub use check::verify;
pub use engine::worker;
use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use store::{Request, Review};
pub use store::{SCHEMA, available};

struct Build {
    task: Option<Request>,
    child: Child,
    since: Instant,
}
impl Drop for Build {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Build {
    fn start(m: &Memory, q: &str) -> Result<Self> {
        let task = Request::open(m, q)?;
        // The guest gets a mode ID only. No project path, conversation or file
        // handles enter its WASM address space.
        let child = Command::new(std::env::current_exe()?)
            .arg("--forge-worker")
            .arg(task.goal.to_string())
            .env_clear()
            .env(
                "SystemRoot",
                std::env::var_os("SystemRoot").context("SystemRoot")?,
            )
            .current_dir(std::env::temp_dir())
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let child = match child {
            Ok(c) => c,
            Err(e) => {
                task.cancel(m)?;
                return Err(e.into());
            }
        };
        Ok(Self {
            task: Some(task),
            child,
            since: Instant::now(),
        })
    }
    fn poll(&mut self, m: &Memory) -> Result<Option<Review>> {
        let request = self.task.as_ref().context("没有待处理任务")?;
        ensure!(request.live(m)?, "关联需求已删除，迟到结果已丢弃");
        ensure!(
            self.since.elapsed() < Duration::from_secs(8),
            "构建超过 8 秒，已停止"
        );
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        ensure!(status.success(), "无法生成或编译插件，旧版保持不变");
        let mut data = Vec::new();
        self.child
            .stdout
            .take()
            .context("无候选")?
            .take(3501)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= 3500, "候选超出上限");
        let bundle = serde_json::from_slice(&data)?;
        let review = Review::prepare(m, self.task.take().unwrap(), bundle);
        if review.is_err() {
            m.db.execute("DELETE FROM forge_pending WHERE scope=?", [&m.scope])?;
        }
        review.map(Some)
    }
    fn stop(&self, m: &Memory) -> Result<()> {
        if let Some(request) = &self.task {
            request.cancel(m)?;
        }
        Ok(())
    }
}

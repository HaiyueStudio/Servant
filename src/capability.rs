//! First-party Windows packages only. The trust list ships inside the host, never with candidates.
use crate::{
    bridge::{Process, token},
    protocol::manifest,
    wardrobe::{read, regular},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::AtomicBool},
};
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Install,
    Disable,
    Enable,
    Uninstall,
    Demo,
}
#[derive(Clone)]
pub struct Change {
    pub op: Op,
}

#[derive(Default)]
pub struct Installed {
    pub enabled: bool,
    pub present: bool,
}
#[derive(Default)]
pub struct State {
    pub resume: Installed,
    pub message: String,
    pub replay: Option<Replay>,
}
fn sha() -> &'static str {
    include_str!("service-pins.txt").trim()
}
fn name() -> &'static str {
    "haiyue.resume"
}
fn binary() -> &'static str {
    "work-resume.exe"
}
fn source() -> Result<PathBuf> {
    let base = std::env::current_exe()?
        .parent()
        .context("程序路径")?
        .join("capabilities");
    regular(&base, true)?;
    Ok(base.join(name()))
}
fn root() -> Result<PathBuf> {
    let h = crate::pipe::home()?;
    fs::create_dir_all(&h)?;
    regular(&h, true)?;
    let path = h.join("services");
    fs::create_dir_all(&path)?;
    regular(&path, true)?;
    Ok(path)
}
fn checked(dir: &Path) -> Result<fs::File> {
    regular(dir, true)?;
    ensure!(fs::read_dir(dir)?.count() == 2, "包内文件不匹配");
    let m = read(&dir.join("plugin.json"), 32768)?;
    ensure!(
        m == serde_json::to_vec(&manifest())?,
        "清单与发布版本不匹配"
    );
    let exe = dir.join(binary());
    regular(&exe, false)?;
    let mut file = fs::OpenOptions::new().read(true).share_mode(1).open(&exe)?;
    ensure!(file.metadata()?.len() <= 240 << 20);
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == sha(),
        "能力程序校验失败，请重新安装匹配版本"
    );
    Ok(file)
}
fn launch(path: &Path, cancel: Arc<AtomicBool>) -> Result<Process> {
    let _lock = checked(path)?;
    let mut cmd = Command::new(path.join(binary()));
    cmd.current_dir(path).arg("--stdio");
    Process::connect(cmd, &manifest(), false, cancel)
}
fn grant() -> Result<PathBuf> {
    Ok(root()?.join(format!("{}.approved", name())))
}
fn status() -> Result<Installed> {
    let path = root()?.join(name());
    let present = path.try_exists()?;
    let enabled = present && read(&grant()?, 128).is_ok_and(|b| b == sha().as_bytes());
    Ok(Installed { enabled, present })
}
pub fn connect(cancel: Arc<AtomicBool>) -> Result<Process> {
    ensure!(status()?.enabled, "未安装或未启用能力插件");
    launch(&root()?.join(name()), cancel)
}
impl State {
    pub fn load() -> Result<Self> {
        Ok(Self {
            resume: status()?,
            ..Default::default()
        })
    }
}
fn remove_file(path: &Path) -> Result<()> {
    if path.try_exists()? {
        regular(path, false)?;
        for _ in 0..24 {
            match fs::remove_file(path) {
                Ok(()) => return Ok(()),
                Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => {
                    std::thread::sleep(std::time::Duration::from_millis(50))
                }
                Err(e) => return Err(e.into()),
            }
        }
        fs::remove_file(path)?
    }
    Ok(())
}
fn uninstall(path: &Path) -> Result<()> {
    if path.try_exists()? {
        regular(path, true)?;
        for leaf in [binary(), "plugin.json"] {
            remove_file(&path.join(leaf))?
        }
        fs::remove_dir(path)?;
    }
    Ok(())
}
impl Change {
    pub fn run(self) -> Result<State> {
        let Self { op } = self;
        let dir = root()?;
        let dest = dir.join(name());
        let marker = grant()?;
        let mut replay = None;
        match op {
            Op::Install | Op::Enable => {
                let staged = dir.join(token()?);
                let result = (|| -> Result<()> {
                    let path = if op == Op::Install {
                        let src = source()?;
                        let _file = checked(&src)?;
                        fs::create_dir(&staged)?;
                        for leaf in [binary(), "plugin.json"] {
                            fs::copy(src.join(leaf), staged.join(leaf))?;
                        }
                        &staged
                    } else {
                        &dest
                    };
                    drop(launch(path, Arc::default())?);
                    if op == Op::Install {
                        ensure!(!dest.try_exists()?, "请先卸载已有版本");
                        fs::rename(&staged, &dest)?;
                    }
                    remove_file(&marker)?;
                    fs::write(&marker, sha())?;
                    Ok(())
                })();
                if staged.try_exists()? {
                    let _ = uninstall(&staged);
                }
                result?;
            }
            Op::Disable | Op::Uninstall => {
                remove_file(&marker)?;
                if op == Op::Uninstall {
                    uninstall(&dest)?
                }
            }
            Op::Demo => {
                replay = Some(demo()?);
            }
        }
        let mut s = State::load()?;
        s.replay = replay;
        s.message = if s.replay.is_none() {
            format!(
                "{}已{}。",
                "工作提醒示例",
                match op {
                    Op::Disable => "停用",
                    Op::Uninstall => "卸载",
                    _ => "启用",
                }
            )
        } else {
            "已开始工作提醒离线演示。".into()
        };
        Ok(s)
    }
}
#[derive(Default)]
struct Inbox {
    revision: u64,
    ready: bool,
    pending: bool,
}
impl Inbox {
    fn apply(&mut self, v: Value) -> Result<bool> {
        let rev = v["revision"].as_u64().context("修订号")?;
        ensure!(
            v["key"] == "sample"
                && matches!(
                    v["state"].as_str(),
                    Some("waiting" | "withdrawn" | "actionable")
                )
        );
        if rev <= self.revision {
            return Ok(false);
        }
        self.revision = rev;
        let ready = v["state"] == "actionable";
        let changed = ready && !self.ready;
        self.ready = ready;
        self.pending = ready && (self.pending || changed);
        Ok(changed)
    }
    fn take(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}
fn demo() -> Result<Replay> {
    let mut timeline = Vec::new();
    let mut p = connect(Arc::default())?;
    let mut inbox = Inbox::default();
    let mut messages = 0;
    for (rev, second, withdraw) in [
        (1, false, false),
        (2, true, false),
        (2, true, false),
        (3, true, false),
        (4, true, true),
    ] {
        let result=p.call(json!({"key":"sample","revision":rev,"task_done":true,"review_ready":second,"withdrawn":withdraw}))?;
        timeline.push(result.clone());
        let activated = inbox.apply(result)?;
        if inbox.take() {
            messages += 1;
        }
        ensure!(messages == usize::from(rev > 1));
        if rev == 4 {
            ensure!(!activated && !inbox.ready)
        }
    }
    for (rev, withdraw) in [(5, false), (6, true)] {
        inbox.apply(p.call(json!({"key":"sample","revision":rev,"task_done":true,"review_ready":true,"withdrawn":withdraw}))?)?;
    }
    ensure!(!inbox.take());
    Ok(Replay {
        timeline: timeline.into(),
        cursor: Inbox::default(),
        next: std::time::Instant::now(),
        shown: 0,
    })
}

pub struct Replay {
    timeline: std::collections::VecDeque<Value>,
    cursor: Inbox,
    next: std::time::Instant,
    shown: usize,
}
impl Replay {
    pub fn tick(
        &mut self,
        popup: &mut crate::presentation::Bubble,
        quiet: bool,
        qa: bool,
    ) -> Result<bool> {
        let now = std::time::Instant::now();
        if now < self.next {
            return Ok(false);
        }
        let Some(step) = self.timeline.pop_front() else {
            return Ok(true);
        };
        self.cursor.apply(step)?;
        if self.cursor.take() && !quiet {
            self.shown += 1;
            popup.cheer("工作提醒 · 离线示例\r\n任务完成，复核已就绪。");
        } else if !self.cursor.ready {
            popup.hide()
        }
        if qa {
            println!(
                "resume revision={} visible={} count={}",
                self.cursor.revision,
                popup.showing(),
                self.shown
            );
            ensure!(
                popup.showing() == self.cursor.ready
                    && self.shown == usize::from(self.cursor.revision >= 2)
            );
        }
        self.next = now + std::time::Duration::from_millis(520);
        Ok(self.timeline.is_empty())
    }
}

pub fn guard() -> Result<()> {
    let h = crate::pipe::home()?;
    ensure!(
        h.starts_with(std::env::temp_dir())
            && std::fs::read(h.join("h2.fixture"))? == b"h2-offline-only",
        "isolated test home required"
    );
    Ok(())
}

//! One foreground extension at a time. Only explicit menu and slash commands
//! can start a foreground process. A separate export channel accepts a user-reviewed draft.
pub(crate) mod export;
mod inbox;
use crate::{
    bridge::Process,
    daily::{Action, Library, SEMANTICS},
    motion::Motion,
    package_files::{read, regular},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Registration {
    id: String,
    title: String,
    version: String,
    executable: PathBuf,
    sha256: String,
}
fn valid_id(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
enum Channel {
    Commands,
    Inbox,
    Export,
}
impl Registration {
    fn load(id: &str) -> Result<Self> {
        ensure!(valid_id(id), "无效扩展名");
        let dir = crate::pipe::home()?.join("extensions");
        regular(&dir, true)?;
        let data = read(&dir.join(format!("{id}.json")), 8192)?;
        let s: Self = serde_json::from_slice(&data)?;
        ensure!(
            s.id == id
                && s.executable.is_absolute()
                && s.sha256.len() == 64
                && !s.title.is_empty()
                && s.title.len() <= 96
                && !s.title.chars().any(char::is_control)
                && s.version.len() <= 32
        );
        Ok(s)
    }
    fn launch(&self, cancel: Arc<AtomicBool>) -> Result<Process> {
        self.launch_channel(cancel, Channel::Commands)
    }
    fn launch_channel(&self, cancel: Arc<AtomicBool>, channel: Channel) -> Result<Process> {
        let exe = &self.executable;
        regular(exe, false)?;
        let mut f = fs::OpenOptions::new().read(true).share_mode(1).open(exe)?;
        let mut h = Sha256::new();
        std::io::copy(&mut f, &mut h)?;
        ensure!(
            format!("{:x}", h.finalize()) == self.sha256,
            "扩展程序已更改，请重新审核安装"
        );
        let manifest = if matches!(channel, Channel::Export) {
            json!({"id":self.id,"version":self.version,"permissions":["reply.explicit","actor.scope","artifact.create"],
                "provides":[{"name":"desktop.export","major":1,"method":"desktop.export"}]})
        } else if matches!(channel, Channel::Inbox) {
            json!({"id":self.id,"version":self.version,"permissions":["inbox.counts","actor.scope"],
                "provides":[{"name":"desktop.inbox","major":1,"method":"desktop.inbox"}]})
        } else {
            json!({"id":self.id,"version":self.version,"permissions":["presentation.suggest","command.explicit","actor.scope"],"provides":[{"name":"desktop.extension","major":1,"method":"desktop.request"}]})
        };
        let mut cmd = Command::new(exe);
        cmd.current_dir(exe.parent().context("目录")?)
            .arg("--stdio");
        if matches!(channel, Channel::Export) {
            cmd.arg("--export-reply");
        } else if matches!(channel, Channel::Inbox) {
            cmd.arg("--inbox");
        }
        Process::connect(cmd, &manifest, false, cancel)
    }
}
fn action(name: &str) -> Option<Action> {
    SEMANTICS.iter().find(|(_, s)| *s == name).map(|x| x.0)
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Display {
    pub active: bool,
    pub writing: bool,
    // Assigned by the host, never by the extension wire format.
    #[serde(skip)]
    pub background: bool,
    pub target: Option<(usize, Motion)>,
    pub note: Option<(String, String)>,
    animation: Option<String>,
    reaction: Option<(String, String)>,
    notice: Option<String>,
}
impl Display {
    fn decode(v: Value) -> Result<Self> {
        let d: Self = serde_json::from_value(v)?;
        ensure!(d.target.is_none_or(|(hw, m)| hw != 0 && m.valid()));
        ensure!(
            d.note
                .as_ref()
                .is_none_or(|(a, b)| a.len() <= 128 && b.len() <= 8192)
        );
        ensure!(d.notice.as_ref().is_none_or(|s| s.len() <= 16384));
        ensure!(
            d.reaction
                .as_ref()
                .is_none_or(|(a, b)| action(a).is_some() && b.len() <= 512)
        );
        ensure!(d.animation.as_deref().is_none_or(|a| action(a).is_some()));
        Ok(d)
    }
    pub fn animation(&self, lib: &Library, t: f32) -> Option<(Action, crate::hya::Pose)> {
        let a = action(self.animation.as_deref()?)?;
        Some(if a == Action::Controller {
            lib.controller(t)
        } else {
            (a, lib.clip(a).sample(t))
        })
    }
}
struct Client {
    id: String,
    scope: String,
    tx: mpsc::SyncSender<Value>,
    rx: mpsc::Receiver<Result<Display>>,
    cancel: Arc<AtomicBool>,
    last: Instant,
}
impl Drop for Client {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Client {
    fn start(reg: Registration, scope: &str) -> Result<Self> {
        let (tx, input) = mpsc::sync_channel::<Value>(4);
        let (send, rx) = mpsc::sync_channel(2);
        let cancel = Arc::<AtomicBool>::default();
        let stop = cancel.clone();
        let actor = scope.to_owned();
        let id = reg.id.clone();
        std::thread::Builder::new()
            .name("desktop-extension".into())
            .spawn(move || {
                let run = || -> Result<()> {
                    let mut process = reg.launch(stop.clone())?;
                    let mut delay = Duration::from_secs(1);
                    let mut check = Instant::now();
                    while !stop.load(Ordering::Acquire) {
                        let mut req = match input.recv_timeout(delay) {
                            Ok(v) => v,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(_) => json!({"op":"poll"}),
                        };
                        if check.elapsed() >= Duration::from_secs(1) {
                            let current = Registration::load(&reg.id).context("扩展已停用")?;
                            ensure!(
                                current.sha256 == reg.sha256
                                    && current.executable == reg.executable,
                                "扩展已更新"
                            );
                            check = Instant::now();
                        }
                        req["scope"] = json!(actor);
                        let background = req["op"] == "poll";
                        let mut d = Display::decode(process.call(req)?)?;
                        d.background = background;
                        delay = Duration::from_millis(if d.active || d.writing { 26 } else { 300 });
                        if send.send(Ok(d)).is_err() {
                            break;
                        }
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    let _ = send.send(Err(e));
                }
            })?;
        Ok(Self {
            id,
            scope: scope.to_owned(),
            tx,
            rx,
            cancel,
            last: Instant::now(),
        })
    }
}
#[derive(Default)]
pub struct Hub {
    pub state: crate::capability::State,
    pub display: Display,
    pub reaction: Option<(Action, String)>,
    client: Option<Client>,
    inbox: inbox::Inbox,
    ids: std::cell::RefCell<Vec<String>>,
}
impl Hub {
    pub fn menu(&self, m: HMENU) {
        let mut ids = self.ids.borrow_mut();
        ids.clear();
        if let Ok(home) = crate::pipe::home()
            && let Ok(dir) = fs::read_dir(home.join("extensions"))
        {
            for entry in dir.flatten().take(64) {
                let f = entry.file_name();
                let Some(id) = f.to_str().and_then(|s| s.strip_suffix(".json")) else {
                    continue;
                };
                if let Ok(r) = Registration::load(id) {
                    let label =
                        crate::panel::wide(&format!("{} · /{} …", r.title.replace('&', "&&"), id));
                    unsafe {
                        AppendMenuW(m, MF_STRING, 20000 + ids.len(), label.as_ptr());
                    }
                    ids.push(id.into());
                }
            }
        }
        if self.client.is_some() {
            unsafe {
                AppendMenuW(m, MF_STRING, 20064, windows_sys::core::w!("停止前台扩展"));
            }
        }
        if let Some(status) = self.inbox.menu_label() {
            let label = crate::panel::wide(&status);
            unsafe {
                AppendMenuW(m, MF_STRING, 20066, label.as_ptr());
            }
        }
        if let Some(id) = self.inbox.id() {
            let label = crate::panel::wide(&format!("停止后台监听 · /{id}"));
            unsafe {
                AppendMenuW(m, MF_STRING, 20065, label.as_ptr());
            }
        }
    }
    pub fn listening(&self) -> bool {
        self.inbox.id().is_some()
    }
    pub fn inbox_tick(&mut self, scope: Option<&str>) -> Option<(String, bool)> {
        self.inbox.tick(scope)
    }
    pub fn clear(&mut self) {
        self.inbox = Default::default();
        self.clear_foreground();
    }
    fn clear_foreground(&mut self) {
        self.client = None;
        self.display = Default::default();
        self.reaction = None;
    }
    pub fn select(&mut self, i: usize, scope: &str) -> Result<()> {
        if i == 20066 {
            self.inbox.status(scope);
            return Ok(());
        }
        if i == 20065 {
            self.inbox.stop(scope);
            return Ok(());
        }
        if i == 20064 {
            self.clear_foreground();
            return Ok(());
        }
        let id = self
            .ids
            .borrow()
            .get(i - 20000)
            .cloned()
            .context("菜单已刷新")?;
        self.send(&id, scope, "")
    }
    fn send(&mut self, id: &str, scope: &str, text: &str) -> Result<()> {
        if self.client.as_ref().is_some_and(|c| c.scope != scope) {
            self.clear();
        }
        self.inbox.bind(Some(scope));
        if self.inbox.route(id, scope, text)? {
            return Ok(());
        }
        let reg = Registration::load(id).context("扩展未注册")?;
        if !self
            .client
            .as_ref()
            .is_some_and(|c| c.id == id && c.scope == scope)
        {
            self.clear_foreground();
            self.client = Some(Client::start(reg, scope)?);
        }
        let req = if text.is_empty() {
            json!({"op":"menu"})
        } else {
            json!({"op":"command","text":text})
        };
        self.client
            .as_ref()
            .unwrap()
            .tx
            .try_send(req)
            .map_err(|_| anyhow::anyhow!("扩展忙或已退出"))
    }
    pub fn route(&mut self, line: &str, scope: &str) -> Result<bool> {
        let Some(raw) = line.strip_prefix('/') else {
            return Ok(false);
        };
        let (id, text) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
        if !valid_id(id) {
            return Ok(false);
        }
        self.send(id, scope, text.trim())?;
        Ok(true)
    }
    pub fn source(&self) -> Option<&str> {
        self.client.as_ref().map(|client| client.id.as_str())
    }
    pub fn tick(&mut self, scope: Option<&str>) -> Option<String> {
        self.inbox.bind(scope);
        let c = self.client.as_mut()?;
        if scope != Some(&c.scope) {
            self.clear();
            return None;
        }
        match c.rx.try_recv() {
            Ok(Ok(mut d)) => {
                c.last = Instant::now();
                if let Some((a, msg)) = d.reaction.take() {
                    self.reaction = action(&a).map(|a| (a, msg))
                }
                let notice = d.notice.take();
                self.display = d;
                notice
            }
            Err(mpsc::TryRecvError::Empty) => {
                if c.last.elapsed() > Duration::from_secs(1) {
                    self.display = Default::default();
                }
                None
            }
            err => {
                let message = match err {
                    Ok(Err(e)) => format!("扩展停止 · {e:#}"),
                    _ => "扩展连接断开".into(),
                };
                self.clear_foreground();
                Some(message)
            }
        }
    }
}
/// Inspect the actual command queue and idle polling path in an isolated test
/// profile. Do not print the body or interpolate it into a subsequent command.
fn reaction_probe(id: &str, command: &str, expected: &str) -> Result<()> {
    let expected_action = action(expected).context("未知扩展动作")?;
    let scope = "whale/fixture";
    let mut hub = Hub::default();
    hub.send(id, scope, command)?;
    let start = Instant::now();
    let mut ready = false;
    loop {
        if let Some(body) = hub.tick(Some(scope)) {
            ensure!(hub.client.is_some(), "测试扩展提前断开");
            if !ready {
                ensure!(hub.reaction.take().is_none(), "命令阶段出现意外动作");
                writeln!(std::io::stdout(), "READY {id}")?;
                std::io::stdout().flush()?;
                ready = true;
            } else if let Some((actual, _)) = hub.reaction.take() {
                ensure!(actual == expected_action, "扩展动作不匹配");
                // A switched profile cannot receive this or any subsequent reply.
                ensure!(
                    hub.tick(Some("maple/fixture")).is_none()
                        && hub.client.is_none()
                        && hub.reaction.is_none()
                );
                writeln!(
                    std::io::stdout(),
                    "PASS {id} reaction={expected} bytes={} digest={:x} switched=true",
                    body.len(),
                    Sha256::digest(body.as_bytes())
                )?;
                return Ok(());
            }
        }
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "等待扩展通知超时"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

pub fn probe() -> Result<()> {
    let id = std::env::args().nth(2).context("extension ID")?;
    ensure!(valid_id(&id), "扩展名称无效");
    let text = std::env::args().nth(3);
    let expected = std::env::args().nth(4);
    if expected.as_deref() == Some("--with-inbox") {
        return inbox::probe(
            &id,
            text.as_deref().context("需要命令")?,
            &std::env::args().nth(5).context("需要测试角色")?,
        );
    }
    if expected.as_deref() == Some("--until-reaction") {
        return reaction_probe(
            &id,
            text.as_deref().context("需要命令")?,
            &std::env::args().nth(5).context("需要动作")?,
        );
    }
    let reg = Registration::load(&id)?;
    let mut proc = reg.launch(Arc::default())?;
    let await_idle = expected.as_deref() == Some("--until-idle");
    let mut active_frames = 0;
    let mut frames = 0;
    let mut last_notice = None;
    let mut previous = false;
    let until = Instant::now() + Duration::from_secs(if await_idle { 42 } else { 25 });
    let mut v = proc.call(
        json!({"scope":"whale/fixture","op":if text.is_some(){"command"}else{"poll"},"text":text}),
    )?;
    loop {
        let d = Display::decode(v)?;
        if d.notice.is_some() {
            last_notice = d.notice;
        }
        if await_idle {
            if d.active {
                active_frames += 1;
            } else if active_frames > 0 {
                writeln!(
                    std::io::stdout(),
                    "PASS {id} returned to idle after {active_frames} frames {last_notice:?}"
                )?;
                return Ok(());
            } else {
                bail!("扩展未进入活动状态 {last_notice:?}")
            }
        } else if let Some(name) = &expected {
            if d.active && d.animation.as_ref() == Some(name) {
                frames += 1;
            } else {
                frames = 0;
            }
            ensure!(!previous || d.active, "扩展提前停止 {last_notice:?}");
            previous = d.active;
        }
        if expected.is_some() && frames >= 12
            || expected.is_none() && (text.is_none() || d.active || last_notice.is_some())
        {
            writeln!(
                std::io::stdout(),
                "PASS {} active={} animation={:?} frames={frames} {:?}",
                id,
                d.active,
                d.animation,
                last_notice
            )?;
            return Ok(());
        }
        if Instant::now() >= until {
            bail!("扩展未达到预期状态 {last_notice:?}")
        }
        std::thread::sleep(Duration::from_millis(35));
        v = proc.call(json!({"scope":"whale/fixture","op":"poll"}))?;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_input() {
        for id in ["..", "a/b", "a\\b", "", "a:b", "A", "a.b"] {
            assert!(!valid_id(id))
        }
        for v in [
            json!({"animation":"exec"}),
            json!({"target":[1,{"kind":"run","x":1.1,"y":0.0,"left":false}]}),
            json!({"command":"cmd"}),
            json!({"background":false}),
        ] {
            assert!(Display::decode(v).is_err())
        }
    }
    #[test]
    fn switching_scope_discards_queued_messages_and_cancels_the_worker() {
        let (tx, _) = mpsc::sync_channel(1);
        let (sender, rx) = mpsc::sync_channel(1);
        let cancel = Arc::<AtomicBool>::default();
        let client = Client {
            id: "example".into(),
            scope: "whale/a".into(),
            tx,
            rx,
            cancel: cancel.clone(),
            last: Instant::now(),
        };
        let mut hub = Hub {
            client: Some(client),
            ..Default::default()
        };
        sender
            .send(Ok(Display {
                notice: Some("private".into()),
                ..Default::default()
            }))
            .unwrap();
        assert!(hub.tick(Some("whale/b")).is_none());
        assert!(cancel.load(Ordering::Acquire));
        assert!(hub.client.is_none());
    }
    #[test]
    fn ordinary_chat_is_private() {
        let mut hub = Hub::default();
        assert!(!hub.route("private text", "x").unwrap());
        assert!(hub.client.is_none())
    }
}

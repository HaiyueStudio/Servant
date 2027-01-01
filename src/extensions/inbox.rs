//! A separate, explicit subscription. This protocol cannot carry message
//! bodies, commands, animation hints or window targets. Never auto-reconnect.
use super::*;
use std::collections::HashSet;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Count {
    project: String,
    waiting: u32,
    latest: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    items: Vec<Count>,
}

fn names(raw: &str) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    let items: Vec<_> = raw.split([',', '，']).map(str::trim).collect();
    ensure!(
        (1..=6).contains(&items.len())
            && items.iter().all(|p| (1..=64).contains(&p.len())
                && p.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c))
                && seen.insert(*p)),
        "请指定 1–6 个不重复的项目代号"
    );
    Ok(items.into_iter().map(str::to_owned).collect())
}

fn decode(response: Value, allowed: &[String], first: bool) -> Result<Vec<Count>> {
    let data: Snapshot = serde_json::from_value(response)?;
    if first {
        ensure!(data.items.len() == allowed.len())
    }
    let mut seen = HashSet::new();
    for row in &data.items {
        ensure!(
            allowed.contains(&row.project)
                && seen.insert(&row.project)
                && row.waiting <= 100
                && row.latest >= 0
                && (row.waiting == 0) == (row.latest == 0),
            "非法收件统计"
        );
    }
    Ok(data.items)
}

type Update = Result<(Instant, Vec<Count>)>;
struct Listener {
    id: String,
    scope: String,
    cancel: Arc<AtomicBool>,
    worker: std::thread::Thread,
    rx: mpsc::Receiver<Update>,
    items: Option<Vec<Count>>,
    fresh: Instant,
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.worker.unpark();
    }
}
impl Listener {
    fn start(reg: Registration, scope: &str, mut allowed: Vec<String>) -> Result<Self> {
        let (send, rx) = mpsc::sync_channel(1);
        let cancel = Arc::<AtomicBool>::default();
        let stop = cancel.clone();
        let actor = scope.to_owned();
        let id = reg.id.clone();
        let worker = std::thread::Builder::new()
            .name("desktop-inbox".into())
            .spawn(move || {
                let mut run = || -> Result<()> {
                    let mut process = reg.launch_channel(stop.clone(), super::Channel::Inbox)?;
                    let mut first = true;
                    let mut busy = 0;
                    while !stop.load(Ordering::Acquire) {
                        let current = Registration::load(&reg.id)?;
                        ensure!(
                            current.sha256 == reg.sha256
                                && current.executable == reg.executable
                                && current.version == reg.version
                        );
                        let req = if first {
                            json!({"op":"subscribe","scope":actor,"projects":allowed})
                        } else {
                            json!({"op":"poll","scope":actor})
                        };
                        let response = process.call(req)?;
                        if response == json!({"busy":true}) {
                            busy += 1;
                            ensure!(busy < 5);
                            std::thread::park_timeout(Duration::from_millis(250));
                            continue;
                        }
                        busy = 0;
                        let items = decode(response, &allowed, first)?;
                        first = false;
                        allowed = items.iter().map(|c| c.project.clone()).collect();
                        if send.send(Ok((Instant::now(), items))).is_err() || allowed.is_empty() {
                            break;
                        }
                        std::thread::park_timeout(Duration::from_secs(1));
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    let _ = send.send(Err(e));
                }
            })?
            .thread()
            .clone();
        Ok(Self {
            id,
            scope: scope.into(),
            cancel,
            worker,
            rx,
            items: None,
            fresh: Instant::now(),
        })
    }
    fn summary(&self) -> String {
        match &self.items {
            None => "正在核对后台监听授权…".into(),
            Some(_) if self.fresh.elapsed() > Duration::from_secs(3) => {
                "正在刷新后台监听状态…".into()
            }
            Some(list) => format!(
                "/{} · 后台监听中\n{}",
                self.id,
                list.iter()
                    .map(|r| format!("{} · 待取 {} 封", r.project, r.waiting))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        }
    }
}

#[derive(Default)]
pub(super) struct Inbox {
    current: Option<Listener>,
    response: Option<(String, String)>,
}
impl Inbox {
    pub(super) fn id(&self) -> Option<&str> {
        self.current.as_ref().map(|c| c.id.as_str())
    }
    pub(super) fn menu_label(&self) -> Option<String> {
        let listener = self.current.as_ref()?;
        let label = match &listener.items {
            Some(rows) if listener.fresh.elapsed() <= Duration::from_secs(3) => {
                let waiting: u32 = rows.iter().map(|r| r.waiting).sum();
                format!("查看后台状态 · {} 个项目，待取 {waiting} 封", rows.len())
            }
            _ => "查看后台状态 · 正在核对".into(),
        };
        Some(label)
    }
    pub(super) fn status(&mut self, scope: &str) {
        self.bind(Some(scope));
        let msg = self
            .current
            .as_ref()
            .map_or_else(|| "未开启后台监听".into(), Listener::summary);
        self.response = Some((scope.into(), msg));
    }
    pub(super) fn bind(&mut self, scope: Option<&str>) {
        if self
            .current
            .as_ref()
            .is_some_and(|c| Some(c.scope.as_str()) != scope)
        {
            self.current = None;
        }
        if self
            .response
            .as_ref()
            .is_some_and(|(s, _)| Some(s.as_str()) != scope)
        {
            self.response = None;
        }
    }
    pub(super) fn stop(&mut self, scope: &str) {
        self.current = None;
        self.response = Some((scope.into(), "后台监听已停止。前台扩展不受影响。".into()));
    }
    pub(super) fn route(&mut self, id: &str, scope: &str, text: &str) -> Result<bool> {
        let (cmd, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        if !matches!(cmd, "后台监听" | "后台状态" | "停止后台监听") {
            return Ok(false);
        }
        self.bind(Some(scope));
        ensure!(
            self.id().is_none_or(|active| active == id),
            "已有其他后台监听，请先从菜单停止"
        );
        match cmd {
            "后台监听" => {
                ensure!(
                    self.current.is_none(),
                    "已有后台监听，更换项目请先停止后台监听"
                );
                let requested = names(arg)?;
                self.current = Some(Listener::start(Registration::load(id)?, scope, requested)?);
                self.response = None;
            }
            "后台状态" => {
                ensure!(arg.is_empty(), "后台状态不需要参数");
                self.status(scope);
            }
            _ => {
                ensure!(
                    arg.is_empty(),
                    "停止后台监听将结束全部后台项目，请勿附加参数"
                );
                self.stop(scope);
            }
        }
        Ok(true)
    }
    pub(super) fn tick(&mut self, scope: Option<&str>) -> Option<(String, bool)> {
        self.bind(scope);
        if let Some((_, msg)) = self.response.take() {
            return Some((msg, false));
        }
        let listener = self.current.as_mut()?;
        let (when, items) = match listener.rx.try_recv() {
            Ok(Ok(pair)) => pair,
            Err(mpsc::TryRecvError::Empty) => return None,
            _ => {
                let initial = listener.items.is_none();
                self.current = None;
                return Some((
                    "后台监听已停止，请检查扩展版本、项目代号、接收授权和当前范围。".into(),
                    !initial,
                ));
            }
        };
        // Never surface a stale queued count after suspension.
        if when.elapsed() > Duration::from_secs(3) {
            return None;
        }
        listener.fresh = when;
        if items.is_empty() {
            self.current = None;
            return Some(("后台监听已停止，所有项目的接收授权均已失效。".into(), true));
        }
        let previous = listener.items.replace(items);
        let Some(previous) = previous else {
            return Some((
                format!(
                    "{}\n只提醒待取数量，不读取正文。跨扩展有效，切换档案或项目自动停止。",
                    listener.summary()
                ),
                false,
            ));
        };
        let now = listener.items.as_ref()?;
        let mut updates = Vec::new();
        for row in previous {
            match now.iter().find(|r| r.project == row.project) {
                None => updates.push(format!("{} 的授权已失效，已停止监听", row.project)),
                Some(new) if new.latest > row.latest => updates.push(format!(
                    "{} 有新消息 · 待取 {} 封",
                    row.project, new.waiting
                )),
                _ => {}
            }
        }
        (!updates.is_empty()).then(|| (format!("/{} · {}", listener.id, updates.join("\n")), true))
    }
}

/// Exercise both real processes in a marked disposable directory. Only count
/// fresh controller replies, never idle frames that reuse a previous display.
pub(super) fn probe(id: &str, command: &str, actor: &str) -> Result<()> {
    let root = std::env::current_exe()?
        .parent()
        .context("missing test root")?
        .to_owned();
    ensure!(
        std::env::var_os("LOCALAPPDATA").as_deref() == Some(root.as_os_str())
            && root
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("servant-inbox-"))
            && root.join("fixture-only").is_file()
            && matches!(actor, "whale" | "maple")
            && id == "play"
            && command.starts_with("陪我玩"),
        "requires isolated inbox game fixture"
    );
    let scope = format!("{actor}/fixture");
    let mut hub = Hub::default();
    hub.send(id, &scope, command)?;
    hub.route("/tools 后台监听 game-fixture", &scope)?;
    let mut phase = 0;
    let mut frames = 0;
    let mut last = Instant::now();
    let mut started = false;
    let mut revoked_at = 0;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        hub.tick(Some(&scope));
        let client = hub.client.as_ref().context("foreground disconnected")?;
        ensure!(client.id == id);
        if client.last > last {
            last = client.last;
            if hub.display.active && hub.display.animation.as_deref() == Some("controller") {
                frames += 1;
                started = true;
            } else {
                ensure!(!started, "controller interrupted");
            }
        }
        if let Some((msg, passive)) = hub.inbox_tick(Some(&scope)) {
            ensure!(!msg.contains("PRIVATE_INBOX"));
            match phase {
                0 => {
                    ensure!(!passive && msg.contains("待取 0 封"));
                    phase = 1;
                }
                2 => {
                    ensure!(passive && msg.contains("待取 1 封") && hub.listening());
                    phase = 3;
                    writeln!(std::io::stdout(), "REVOKE")?;
                    std::io::stdout().flush()?;
                }
                3 => {
                    ensure!(passive && !hub.listening() && msg.contains("授权均已失效"));
                    phase = 4;
                    revoked_at = frames;
                }
                _ => bail!("unexpected notification"),
            }
        }
        if phase == 1 && frames >= 12 {
            phase = 2;
            writeln!(std::io::stdout(), "DELIVER")?;
            std::io::stdout().flush()?;
        }
        if phase == 4 && frames >= revoked_at + 12 {
            ensure!(!hub.listening() && hub.display.active);
            hub.clear();
            writeln!(
                std::io::stdout(),
                "PASS {actor} simultaneous game frames={frames} after_revoke={}",
                frames - revoked_at
            )?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    bail!("inbox test timeout phase={phase}, frames={frames}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allow_only_subscribed_counts() -> Result<()> {
        for bad in [
            "",
            "a,n,n",
            "a,b,c,d,e,f,g",
            "a，",
            "a | send",
            "/tools",
            "a b",
        ] {
            assert!(names(bad).is_err());
        }
        let allowed = names("a，studio")?;
        let row = json!({"project":"a","waiting":1,"latest":2});
        let partial = json!({"items":[row]});
        assert!(decode(partial.clone(), &allowed, true).is_err());
        assert_eq!(decode(partial, &allowed, false)?.len(), 1);
        for bad in [
            json!({"items":[row,row]}),
            json!({"items":[row],"notice":"untrusted"}),
            json!({"items":[row],"active":true}),
            json!({"items":[{"project":"other","waiting":1,"latest":1}]}),
            json!({"items":[{"project":"a","waiting":101,"latest":200}]}),
            json!({"items":[{"project":"a","waiting":0,"latest":1}]}),
            json!({"items":[{"project":"a","waiting":1,"latest":1,"body":"private"}]}),
        ] {
            assert!(decode(bad, &allowed, false).is_err())
        }
        Ok(())
    }
    #[test]
    fn dropping_scope_ignores_counts_and_prevents_renewal() -> Result<()> {
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Arc::<AtomicBool>::default();
        let scope = "whale/fixture";
        let mut hub = Hub::default();
        hub.inbox.current = Some(Listener {
            id: "tools".into(),
            scope: scope.into(),
            rx,
            worker: std::thread::current(),
            cancel: cancel.clone(),
            items: None,
            fresh: Instant::now(),
        });
        let emit = |latest: i64| {
            tx.send(Ok((
                Instant::now(),
                vec![Count {
                    project: "fixture".into(),
                    waiting: 1,
                    latest,
                }],
            )))
            .unwrap()
        };
        emit(5);
        assert!(!hub.inbox_tick(Some(scope)).unwrap().1);
        assert!(
            hub.inbox
                .menu_label()
                .unwrap()
                .contains("1 个项目，待取 1 封")
        );
        emit(5);
        assert!(hub.inbox_tick(Some(scope)).is_none());
        emit(6);
        assert!(hub.inbox_tick(Some(scope)).unwrap().1);
        assert!(hub.route("/tools 后台监听 another", scope).is_err());
        assert!(hub.route("/tools 后台状态", scope)?);
        emit(7);
        hub.tick(Some("whale/different"));
        assert!(hub.inbox_tick(Some(scope)).is_none() && !hub.listening());
        assert!(cancel.load(Ordering::Acquire));
        assert!(hub.route("/tools 后台状态", scope)?);
        assert!(hub.inbox_tick(Some(scope)).unwrap().0.contains("未开启"));
        Ok(())
    }
}

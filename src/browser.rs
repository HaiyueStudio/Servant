//! Isolated navigation and explicit browser commands.
use crate::panel::{put, wide};
use anyhow::{Context, Result, bail, ensure};
use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use std::{
    borrow::Cow,
    num::NonZeroIsize,
    ptr::{null, null_mut},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*},
    core::w,
};
use wry::{
    NewWindowResponse, PermissionResponse, WebContext, WebView, WebViewBuilder,
    WebViewBuilderExtWindows, http::Response,
};
#[derive(Debug, PartialEq)]
pub enum Command {
    Help,
    Draft(String),
    Web(String),
    Read,
    Links,
    Follow(usize),
    Back,
    Forward,
    Up,
    Down,
    Refresh,
    Close,
}
impl Command {
    pub fn parse(input: &str) -> Option<Self> {
        let msg = input.trim().trim_start_matches('/');
        let arg = |prefix: &str| {
            msg.strip_prefix(prefix)
                .map(str::trim)
                .filter(|x| !x.is_empty())
        };
        Some(match msg {
            "工具帮助" | "help" => Self::Help,
            "打开浏览器" => Self::Web("https://www.bing.com/".into()),
            "后退" | "浏览器后退" => Self::Back,
            "前进" | "浏览器前进" => Self::Forward,
            "上翻" | "向上滚动" => Self::Up,
            "下翻" | "向下滚动" => Self::Down,
            "刷新" | "刷新网页" => Self::Refresh,
            "关闭浏览器" => Self::Close,
            "网页链接" | "搜索结果" => Self::Links,
            "读取网页" | "读取当前网页" => Self::Read,
            _ => {
                if let Some(s) = arg("打开链接 ") {
                    Self::Follow(s.parse().unwrap_or_default())
                } else if let Some(s) = arg("开发草稿 ") {
                    Self::Draft(s.into())
                } else if let Some(s) = arg("搜索 ")
                    .or_else(|| arg("帮我搜索一下"))
                    .or_else(|| arg("帮我搜索"))
                    .or_else(|| arg("帮我搜一下"))
                    .or_else(|| arg("搜索一下"))
                    .or_else(|| arg("search "))
                    .or_else(|| arg("搜索："))
                {
                    let mut u = url::Url::parse("https://www.bing.com/search").ok()?;
                    u.query_pairs_mut().append_pair("q", s);
                    Self::Web(u.to_string())
                } else {
                    Self::Web(
                        arg("打开 ")
                            .or_else(|| arg("打开网页"))
                            .or_else(|| arg("open "))?
                            .into(),
                    )
                }
            }
        })
    }
    pub fn confirmation(&self) -> Option<String> {
        match self {
            Self::Web(u) => Some(format!(
                "在桌宠的独立浏览器中访问以下地址？\n\n{u}\n\n仅导航到该地址，不发送记忆或对话记录。"
            )),
            Self::Draft(s) => Some(format!(
                "将这项需求预填到 Codex 新草稿？需在客户端自行发送。\n\n{s}"
            )),
            _ => None,
        }
    }
}

fn web_url(s: &str) -> bool {
    s.len() <= 4096
        && !s.contains(['\\', '\r', '\n', '\0'])
        && url::Url::parse(s).is_ok_and(|u| {
            u.scheme() == "https"
                && u.password().is_none()
                && u.username().is_empty()
                && u.has_host()
        })
}

struct Host(HWND);
impl HasWindowHandle for Host {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        let raw = Win32WindowHandle::new(
            NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?,
        );
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(raw)) })
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

struct Frame {
    view: WebView,
    host: Host,
    _context: WebContext,
}
impl Frame {
    fn open(location: &str, _unused: Option<()>, fixture: bool) -> Result<Self> {
        let title = "海月 · 独立浏览器";
        let host = Host(unsafe {
            let w = (GetSystemMetrics(SM_CXSCREEN) - 100).clamp(720, 1200);
            let h = (GetSystemMetrics(SM_CYSCREEN) - 90).clamp(550, 940);
            CreateWindowExW(
                0,
                w!("Haiyue.Pet.Memory"),
                wide(title).as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                36,
                24,
                w,
                h,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        });
        ensure!(!host.0.is_null(), "无法创建工具窗口");
        let folder = if fixture {
            std::env::temp_dir().join("HaiyuePet-QA")
        } else {
            crate::pipe::home()?
        }
        .join("Browser");
        std::fs::create_dir_all(&folder)?;
        let mut context = WebContext::new(Some(folder));

        let mut builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_incognito(true)
            .with_https_scheme(true)
            .with_devtools(false)
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_permission_handler(|_| PermissionResponse::Deny);
        if fixture {
            builder=builder.with_custom_protocol("sample".into(),|_,r|{
                    let html:&'static [u8]=if r.uri().path()=="/next"{b"<title>Next</title><p>second document</p>"}else{b"<title>Sample</title><a href='/next'>Result</a><p>first document</p><div style='height:5000px'></div>"};
                    Response::builder().header("Content-Type","text/html").body(Cow::Borrowed(html)).unwrap()
                });
        }
        let h = host.0 as isize;
        builder = builder.with_navigation_handler(move |u| {
            if !web_url(&u) {
                return false;
            }
            let title = format!(
                "海月 · 独立浏览器    {}",
                u.chars().take(150).collect::<String>()
            );
            put(h as HWND, &title);
            true
        });
        let view = builder
            .with_url(location)
            .build(&host)
            .context("启动 WebView2 失败，请检查运行时")?;
        unsafe {
            ShowWindow(host.0, SW_SHOW);
            SetForegroundWindow(host.0);
        }
        view.focus()?;
        Ok(Self {
            view,
            host,
            _context: context,
        })
    }
    fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.host.0) != 0 }
    }
}
#[derive(Default)]
pub struct Tools {
    browser: Option<Frame>,
    reading: Option<(Receiver<String>, Instant, bool)>,
    links: Vec<String>,
}
impl Tools {
    pub fn clear_scope(&mut self) {
        *self = Self::default();
    }
    pub fn resolve(&self, cmd: Command) -> Result<Command> {
        if let Command::Follow(i) = cmd {
            let url = self
                .links
                .get(i.wrapping_sub(1))
                .context("请先输入「网页链接」，再选择列表中的编号。")?;
            return Ok(Command::Web(url.clone()));
        }
        Ok(cmd)
    }
    pub fn run(&mut self, cmd: Command) -> Result<String> {
        use Command::*;
        match cmd {
            Help => return Ok("搜索 关键词 · 打开 https://example.org · 读取网页 · 网页链接 · 后退 · 前进 · 关闭浏览器".into()),
            Draft(s) => {
crate::links::draft(&s)?;
                return Ok("已预填开发草稿，请到 Codex 核对项目和需求后发送。".into());
            }
            Web(url) => {
                ensure!(web_url(&url), "仅支持没有内嵌账号密码的 HTTPS 地址。");
                self.reading = None;
                self.links.clear();
                if let Some(f) = &self.browser {
                    f.view.load_url(&url)?;
                    unsafe {
                        ShowWindow(f.host.0, SW_RESTORE);
                        SetForegroundWindow(f.host.0);
                    }
                } else {
                    self.browser = Some(Frame::open(&url, None, false)?);
                }
                return Ok(
                    "正在打开网页。可以输入「读取网页」「网页链接」「下翻」或「后退」。".into(),
                );
            }
            Close => {
                self.browser = None;
                self.links.clear();
                self.reading = None;
                return Ok("已关闭独立浏览器。".into());
            }
            _ => {}
        }
        let f = self
            .browser
            .as_ref()
            .context("请先输入「搜索 关键词」或「打开 https://…」。")?;
        self.reading = None;
        self.links.clear();
        match cmd {
            Up => f
                .view
                .evaluate_script("window.scrollBy(0,-innerHeight*.8)")?,
            Down => f
                .view
                .evaluate_script("window.scrollBy(0,innerHeight*.8)")?,
            Back => f.view.go_back()?,
            Forward => f.view.go_forward()?,
            Refresh => f.view.reload()?,
            Read | Links => {
                let (tx, rx) = channel();
                let links = cmd == Links;
                let js = if links {
                    r#"Array.from(document.querySelectorAll(document.querySelector('#b_results h2 a')?'#b_results h2 a':'a[href]')).filter(a=>a.offsetWidth&&a.innerText.trim()&&a.href.startsWith('https://')).slice(0,8).map(a=>[a.innerText.trim().slice(0,72),a.href.slice(0,4097)])"#
                } else {
                    "(document.body?.innerText||'').trim().slice(0,1600)"
                };
                f.view.evaluate_script_with_callback(js, move |s| {
                    let _ = tx.send(s);
                })?;
                self.reading = Some((rx, Instant::now(), links));
                return Ok("正在读取当前网页…".into());
            }
            _ => bail!("未知网页操作"),
        }
        Ok("已向独立浏览器发送操作。".into())
    }
    pub fn poll(&mut self) -> Option<String> {
        if self.browser.as_ref().is_some_and(|f| !f.visible()) {
            self.browser = None;
            self.reading = None;
            self.links.clear();
        }
        let (rx, start, links) = self.reading.as_ref()?;
        let Ok(s) = rx.try_recv() else {
            if start.elapsed() < Duration::from_secs(8) {
                return None;
            }
            self.reading = None;
            return Some("读取超时，请等待页面加载后重试。".into());
        };
        let links = *links;
        self.reading = None;
        let mut result = String::new();
        if links {
            for (label, url) in serde_json::from_str::<Vec<(String, String)>>(&s)
                .unwrap_or_default()
                .into_iter()
                .take(8)
            {
                if web_url(&url) {
                    self.links.push(url);
                    result.push_str(&format!(
                        "{}. {}\n",
                        self.links.len(),
                        label.replace(['\r', '\n'], " ")
                    ));
                }
            }
        } else if let Ok(t) = serde_json::from_str::<String>(&s) {
            result = t;
        }
        if result.is_empty() {
            return Some("暂时没有可读内容，请等待加载后重试。".into());
        }
        Some(format!(
            "**网页摘录 · 仅本地显示**\n\n~~~\n{}\n~~~",
            result.replace('~', "～")
        ))
    }
}
// Exercise a separate WebView2 against local documents, with no remote queries.
pub fn check_browser() -> Result<()> {
    let _panel = crate::panel::Panel::new()?;
    let mut t = Tools {
        browser: Some(Frame::open("sample://localhost/start", None, true)?),
        ..Default::default()
    };
    let wait = |tools: &mut Tools, cmd: fn() -> Command, needle: &str| -> Result<()> {
        let start = Instant::now();
        let mut msg = MSG::default();
        loop {
            ensure!(
                start.elapsed().as_secs() < 12,
                "browser fixture timeout: {needle}"
            );
            unsafe {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if let Some(text) = tools.poll()
                && text.contains(needle)
            {
                return Ok(());
            }
            if tools.reading.is_none() {
                tools.run(cmd())?;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    wait(&mut t, || Command::Read, "first document")?;
    t.run(Command::Down)?;
    wait(&mut t, || Command::Links, "Result")?;
    t.run(t.resolve(Command::Follow(1))?)?;
    wait(&mut t, || Command::Read, "second document")?;
    t.run(Command::Back)?;
    wait(&mut t, || Command::Read, "first document")?;
    t.run(Command::Forward)?;
    wait(&mut t, || Command::Read, "second document")?;
    t.run(Command::Close)?;
    ensure!(t.browser.is_none());
    println!("PASS WebView2 local pages, read, scroll, links, follow, back/forward and close");
    Ok(())
}

#[test]
fn project_switch_detaches_pending_read_and_numbered_links() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut tools = Tools {
        links: vec!["https://example.org/private".into()],
        reading: Some((rx, Instant::now(), true)),
        ..Default::default()
    };
    assert!(tools.resolve(Command::Follow(1)).is_ok());
    tools.clear_scope();
    assert!(tx.send("old".into()).is_err());
    assert!(tools.poll().is_none() && tools.resolve(Command::Follow(1)).is_err());
}

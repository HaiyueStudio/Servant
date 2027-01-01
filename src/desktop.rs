use crate::capability::{Change, Op as Manage};
use crate::{
    cast::{Catalog, Menu, Op, Screen},
    daily::{self, Action as Reaction},
    gpu::Gpu,
    hya::{Atlas, Pose},
    roles::{Character, Pack},
    runtime::{Host, View, Work},
    wardrobe::{self, Candidate, Wardrobe},
};
use crate::{
    memory::Memory,
    panel::{COMMAND, Panel},
};
use anyhow::{Context, Result, ensure};
use std::{
    num::NonZeroIsize,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, RemoteDesktop::*},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

const SWITCH: u32 = WM_APP + 44;
const LIFECYCLE: u32 = WM_APP + 43;
const POWER: usize = 1;
const LOCK: usize = 2;
fn clamp_origin(r: RECT, area: RECT) -> (i32, i32) {
    let axis =
        |start: i32, end: i32, min: i32, max: i32| start.clamp(min, (max - (end - start)).max(min));
    (
        axis(r.left, r.right, area.left, area.right),
        axis(r.top, r.bottom, area.top, area.bottom),
    )
}
fn keep_visible(hwnd: HWND) {
    unsafe {
        let r = bounds(hwnd);
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        ) == 0
        {
            return;
        }
        let area = monitor.rcWork;
        let (x, y) = clamp_origin(r, area);
        if x != r.left || y != r.top {
            SetWindowPos(
                hwnd,
                null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_POWERBROADCAST => {
                match wp as u32 {
                    PBT_APMSUSPEND => {
                        PostMessageW(hwnd, LIFECYCLE, POWER, 1);
                    }
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                        PostMessageW(hwnd, LIFECYCLE, POWER, 0);
                    }
                    _ => {}
                }
                1
            }
            WM_WTSSESSION_CHANGE => {
                match wp as u32 {
                    WTS_SESSION_LOCK => {
                        PostMessageW(hwnd, LIFECYCLE, LOCK, 1);
                    }
                    WTS_SESSION_UNLOCK => {
                        PostMessageW(hwnd, LIFECYCLE, LOCK, 0);
                    }
                    _ => {}
                }
                0
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                keep_visible(hwnd);
                0
            }
            WM_CLOSE => {
                PostQuitMessage(0);
                0
            }
            WM_DPICHANGED => {
                let r = *(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            WTSUnRegisterSessionNotification(self.0);
            DestroyWindow(self.0);
        }
    }
}

fn create_window(character: &Character, interactive_test: bool) -> Result<Window> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: w!("Haiyue.Pet.M01"),
            hCursor: LoadCursorW(null_mut(), IDC_HAND),
            ..Default::default()
        };
        ensure!(
            RegisterClassW(&class) != 0,
            "RegisterClass: {}",
            std::io::Error::last_os_error()
        );
        let mut work = RECT::default();
        ensure!(
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0) != 0,
            "no desktop"
        );
        let size = (256 * GetDpiForSystem() / 96) as i32;
        let mode = if interactive_test {
            WS_EX_APPWINDOW
        } else {
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
        };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP | mode,
            class.lpszClassName,
            format!("海月 · {}\0", character.display_name)
                .encode_utf16()
                .collect::<Vec<_>>()
                .as_ptr(),
            WS_POPUP,
            work.right - size - 36 - if interactive_test { size + 24 } else { 0 },
            work.bottom - size - 12,
            size,
            size,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        ensure!(
            !hwnd.is_null(),
            "CreateWindow: {}",
            std::io::Error::last_os_error()
        );
        if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) == 0 {
            eprintln!(
                "Session notifications unavailable: {}",
                std::io::Error::last_os_error()
            );
        }
        Ok(Window(hwnd))
    }
}
fn bounds(hwnd: HWND) -> RECT {
    unsafe {
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect);
        rect
    }
}

// Build a scanline region in screen pixels. Unlike HTTRANSPARENT, this passes clicks
// through the invisible area to windows owned by other applications.
fn mask(hwnd: HWND, a: &Atlas, pose: Pose, n: i32) -> Result<()> {
    ensure!((32..=2048).contains(&n), "Unexpected DPI size {n}");
    let mut data = vec![32i32, 1, 0, 0, 0, 0, n, n]; // RGNDATAHEADER + sorted RECT array
    for y in 0..n {
        let mut start = None;
        for x in 0..=n {
            let hit = x < n
                && a.hit(
                    pose,
                    (x as f32 + 0.5) / n as f32,
                    (y as f32 + 0.5) / n as f32,
                );
            if hit {
                start.get_or_insert(x);
            } else if let Some(left) = start.take() {
                data.extend_from_slice(&[left, y, x, y + 1]);
            }
        }
    }
    data[2] = (data.len() as i32 - 8) / 4;
    data[3] = data[2] * 16;
    ensure!(data[2] > 0, "empty region");
    unsafe {
        let region = ExtCreateRegion(null(), (data.len() * 4) as u32, data.as_ptr().cast());
        ensure!(!region.is_null(), "ExtCreateRegion failed");
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
            anyhow::bail!("SetWindowRgn failed");
        }
    }
    Ok(())
}

fn cursor() -> POINT {
    unsafe {
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        p
    }
}
fn menu(
    hwnd: HWND,
    monitor: Option<&crate::monitor::Monitor>,
    c: &Character,
    opts: wardrobe::Options,
    preview: Option<&Candidate>,
    extra: Option<&str>,
    lists: (
        &[std::path::PathBuf],
        &[String],
        &Menu,
        Option<&crate::extensions::Hub>,
        Option<&mut crate::feeds::Hub>,
    ),
) -> i32 {
    unsafe {
        let (sources, plugins, avatars, tools, feeds) = lists;
        let m = CreatePopupMenu();
        let p = cursor();
        let label = |s: &str| crate::panel::wide(&s.replace("{}", &c.display_name));
        AppendMenuW(m, MF_STRING, 5, label("和{}聊天…").as_ptr());

        if let Some(hub) = feeds {
            let _ = hub.menu(m);
        }
        if let Some(tools) = tools {
            let caps = CreatePopupMenu();
            tools.menu(caps);
            let (base, title, status) = (45usize, "工作提醒示例", &tools.state.resume);
            let add = |i: usize, verb: &str| {
                AppendMenuW(
                    caps,
                    MF_STRING,
                    base + i,
                    crate::panel::wide(&format!("{verb} · {title}")).as_ptr(),
                );
            };
            if status.present {
                if status.enabled {
                    add(1, "停用");
                    add(4, "运行离线示例");
                } else {
                    add(2, "启用");
                }
                add(3, "卸载");
            } else {
                add(0, "安装");
            }
            AppendMenuW(m, MF_POPUP, caps as usize, w!("能力插件"));
        }
        AppendMenuW(m, MF_STRING, 33, w!("浏览器与搜索帮助…"));
        AppendMenuW(m, MF_STRING, 1, w!("挥挥手"));
        let reactions = CreatePopupMenu();
        for (i, (_, text)) in daily::MENU.iter().enumerate() {
            AppendMenuW(
                reactions,
                MF_STRING,
                23 + i,
                crate::panel::wide(text).as_ptr(),
            );
        }
        AppendMenuW(reactions, MF_STRING, 29, w!("打开电脑写代码"));
        AppendMenuW(m, MF_POPUP, reactions as usize, w!("日常动作"));
        AppendMenuW(m, MF_STRING, 18, w!("电脑操作练习…"));
        AppendMenuW(m, MF_STRING, 22, w!("工具工坊…"));
        let title = match monitor {
            Some(m) => format!(
                "任务与能力（{}）{}",
                m.tasks.list().len(),
                if m.suggested {
                    " · 有学习建议"
                } else {
                    ""
                }
            ),
            None => "任务监听未连接".into(),
        };
        AppendMenuW(m, MF_STRING, 4, crate::panel::wide(&title).as_ptr());
        AppendMenuW(m, MF_STRING, 3, label("{}的记忆…").as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        let actors = CreatePopupMenu();
        for (i, (id, label)) in avatars.profiles.iter().enumerate() {
            AppendMenuW(
                actors,
                MF_STRING | if *id == c.id { MF_CHECKED } else { 0 },
                600 + i,
                crate::panel::wide(label).as_ptr(),
            );
        }
        AppendMenuW(
            m,
            MF_POPUP,
            actors as usize,
            label("切换角色档案 · {}").as_ptr(),
        );
        let skins = CreatePopupMenu();
        for (i, (item, _, checked)) in avatars.items().iter().enumerate() {
            AppendMenuW(
                skins,
                MF_STRING | if *checked { MF_CHECKED } else { 0 },
                700 + i,
                crate::panel::wide(item).as_ptr(),
            );
        }
        AppendMenuW(
            m,
            MF_POPUP,
            skins as usize,
            if avatars.preview.is_some() {
                w!("形象插件 · 预览中")
            } else {
                w!("形象插件")
            },
        );
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        let behavior = CreatePopupMenu();
        for (id, s, on) in [
            (10, "主动问候", opts.proactive),
            (28, "暂停待机小动作（本次）", opts.pause_daily),
            (11, "夜间安静   22:00–08:00", opts.night),
            (12, "减少动作幅度", opts.reduce),
        ] {
            AppendMenuW(
                behavior,
                MF_STRING | if on { MF_CHECKED } else { 0 },
                id,
                crate::panel::wide(s).as_ptr(),
            );
        }
        AppendMenuW(m, MF_POPUP, behavior as usize, w!("互动设置"));
        if avatars.preview.is_none()
            && avatars.skin == format!("haiyue.{}", c.id)
            && matches!(c.id.as_str(), "whale" | "maple")
        {
            let packs = CreatePopupMenu();
            if c.id == "whale" {
                AppendMenuW(packs, MF_STRING, 20, w!("AI 生成三组新动作…"));
                AppendMenuW(packs, MF_STRING, 21, w!("停止生成"));
                AppendMenuW(packs, MF_SEPARATOR, 0, null());
            }
            if let Some(action) = extra {
                AppendMenuW(
                    m,
                    MF_STRING,
                    13,
                    crate::panel::wide(&format!("播放 · {action}")).as_ptr(),
                );
            }
            if let Some(current) = preview {
                AppendMenuW(
                    packs,
                    MF_STRING,
                    14,
                    crate::panel::wide(&format!("应用 · {}", current.name)).as_ptr(),
                );
                AppendMenuW(packs, MF_STRING, 15, w!("取消预览"));
                AppendMenuW(packs, MF_SEPARATOR, 0, null());
            }
            for (i, path) in sources.iter().enumerate() {
                AppendMenuW(
                    packs,
                    MF_STRING,
                    100 + i,
                    crate::panel::wide(&format!("预览 · {}", crate::studio::title(path))).as_ptr(),
                );
            }
            AppendMenuW(packs, MF_SEPARATOR, 0, null());
            AppendMenuW(packs, MF_STRING, 16, w!("恢复上一版"));
            AppendMenuW(packs, MF_STRING, 17, w!("恢复形象默认动作"));
            AppendMenuW(
                m,
                MF_POPUP,
                packs as usize,
                if preview.is_some() {
                    w!("动作包 · 预览中")
                } else {
                    w!("动作包")
                },
            );
        }
        let extensions = CreatePopupMenu();
        for (i, id) in plugins.iter().enumerate() {
            AppendMenuW(
                extensions,
                MF_STRING,
                200 + i,
                crate::panel::wide(&format!("运行 · {id}")).as_ptr(),
            );
        }
        AppendMenuW(extensions, MF_STRING, 19, w!("撤销本次插件授权"));
        AppendMenuW(m, MF_POPUP, extensions as usize, w!("隔离插件"));
        AppendMenuW(m, MF_STRING, 2, label("退出{}").as_ptr());
        let result = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(m);
        result
    }
}

pub fn report(message: &str) {
    let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            w!("海月桌宠"),
            MB_ICONWARNING | MB_OK,
        );
    }
}

fn observe(m: Option<&Memory>, panel: Option<&Panel>, event: &str) -> bool {
    let Some(m) = m else { return false };
    let Ok(items) = m.interact(event) else {
        return false;
    };
    if let Some(p) = panel {
        let _ = p.stats(m);
    }
    // Only a locally derived statistic can prolong the greeting. Free text is data.
    items
        .iter()
        .any(|i| i.kind == "互动" && i.text.contains("轻触较多"))
}

fn legacy_outfit(wardrobe: &Wardrobe, menu: &Menu, pack: &mut Pack) {
    let id = &pack.character.id;
    if menu.preview.is_none()
        && menu.skin == format!("haiyue.{id}")
        && matches!(id.as_str(), "whale" | "maple")
        && let Ok(old) = wardrobe.stored(id, 0).or_else(|_| wardrobe.stored(id, 1))
    {
        *pack = old;
    }
}

pub fn run(smoke: bool) -> Result<()> {
    let soak = std::env::args().any(|arg| arg == "--soak");
    let lifecycle_test = std::env::args().any(|arg| arg == "--lifecycle-test");
    let interactive = std::env::args().any(|arg| arg == "--interaction-test");
    let cast_test = smoke && std::env::args().any(|arg| arg == "--cast-test");
    let practice = !smoke && std::env::args().nth(1).as_deref() == Some("--computer");
    let demo = !smoke && std::env::args().nth(1).as_deref() == Some("--workshop");
    let open_workshop =
        demo || (!smoke && std::env::args().nth(1).as_deref() == Some("--open-workshop"));
    let bench = std::env::args().nth(1).as_deref() == Some("--idle-bench");
    let preflight = std::env::args().nth(1).as_deref() == Some("--update-probe");
    let mut result_trial = std::env::args()
        .any(|s| s == "--results-test")
        .then(crate::chat::result_trial::Trial::new)
        .transpose()?;
    let speech_test = std::env::args().any(|s| s == "--speech-test");
    let typing_test = std::env::args().any(|s| s == "--typing-test");
    let typing_demo = typing_test || std::env::args().any(|s| s == "--typing-demo");
    let speech_demo = result_trial.is_some()
        || typing_demo
        || speech_test
        || std::env::args().any(|s| s == "--speech-demo");
    let daily_test = std::env::args().nth(1).as_deref() == Some("--daily-test");
    let daily_demo = daily_test || std::env::args().nth(1).as_deref() == Some("--daily-demo");
    let mut qa = crate::cast_qa::Probe::from_args()?;
    let resume_qa = std::env::args().nth(1).as_deref() == Some("--resume-qa");
    if resume_qa {
        crate::capability::guard()?;
    }
    let isolated = resume_qa
        || qa.is_some()
        || speech_demo
        || daily_demo
        || preflight
        || bench
        || demo
        || smoke
        || soak
        || interactive
        || lifecycle_test
        || practice;
    // Only a single process may publish this user's listener and update settings.
    let _instance = if !isolated && let Ok(home) = crate::pipe::home() {
        std::fs::create_dir_all(&home)?;
        let lock = std::fs::File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(home.join("pet.lock"))?;
        lock.try_lock()
            .context("桌宠已在运行或目录无法锁定。请右键当前角色打开菜单。")?;
        Some(lock)
    } else {
        None
    };
    let harness_test = smoke && std::env::args().any(|a| a == "--harness-test");
    let mut host_states = std::collections::HashSet::new();
    let mut host_actions = vec![];
    let mut monitor = if harness_test {
        let dir = std::env::temp_dir().join(format!("pet-harness-test-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        Some(crate::monitor::Monitor::open_at(&dir, "whale")?)
    } else if soak {
        let dir = std::env::temp_dir().join(format!("pet-soak-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let m = crate::monitor::Monitor::open_at(&dir, "qa")?;
        println!("listener=on isolated=true");
        Some(m)
    } else if isolated {
        None
    } else {
        crate::monitor::Monitor::open("whale")
            .map_err(|e| eprintln!("listener unavailable: {e}"))
            .ok()
    };
    let old_selection = monitor
        .as_ref()
        .and_then(|m| m.journal.selected().ok())
        .unwrap_or_else(|| {
            if (typing_demo || result_trial.is_some()) && std::env::args().any(|s| s == "--maple") {
                "maple".into()
            } else {
                "whale".into()
            }
        });
    let safe = std::env::args().any(|a| a == "--safe-avatars");
    let gallery_trial = result_trial.as_ref().is_some_and(|t| t.gallery);
    let storage = if gallery_trial {
        let home = crate::pipe::home()?;
        ensure!(home.join("avatars.sqlite3").is_file() && !safe);
        Some(home)
    } else if let Some(q) = &qa {
        Some(q.dir.clone())
    } else if isolated || safe {
        None
    } else {
        crate::pipe::home().ok()
    };
    let mut root = std::env::current_exe()?
        .parent()
        .context("缺少程序目录")?
        .join("avatars");
    if safe {
        root = std::path::PathBuf::new();
    }
    let selected = storage
        .as_ref()
        .and_then(|dir| crate::cast::old_selection(dir))
        .unwrap_or(old_selection);
    let boot = || -> Result<_> {
        let db = if let Some(dir) = &storage {
            rusqlite::Connection::open(dir.join("avatars.sqlite3"))?
        } else {
            rusqlite::Connection::open_in_memory()?
        };
        Host::start(Catalog::new(db, root, &selected)?)
    };
    let (
        mut runtime,
        Screen {
            mut pack,
            mut library,
            menu: mut avatars,
        },
    ) = match boot() {
        Ok(v) => v,
        Err(e) if qa.is_none() && !gallery_trial => {
            eprintln!("形象库不可用 {e}");
            Host::start(Catalog::new(
                rusqlite::Connection::open_in_memory()?,
                Default::default(),
                &selected,
            )?)?
        }
        Err(e) => return Err(e),
    };
    let follow_gallery = storage.is_some() && (!isolated || gallery_trial) && !safe;
    if let Some(m) = monitor.as_mut()
        && let Err(e) = m.switch(&pack.character.id)
    {
        eprintln!("listener: {e}");
        monitor = None;
    }
    let mut wardrobe = if isolated {
        Wardrobe::open(std::path::Path::new(":memory:"))?
    } else {
        crate::pipe::home()
            .and_then(|d| Wardrobe::open(&d.join("outfits.sqlite3")))
            .or_else(|_| {
                report("外观库无法打开。将使用内置角色，仅支持预览，无法保存外观或偏好。");
                Wardrobe::fallback()
            })?
    };
    let mut job: Option<crate::studio::Job> = None;
    let mut extensions = crate::plugins::Session::default();
    let mut preview: Option<Candidate> = None;
    let mut special: Option<Instant> = None;
    let mut interacted = Instant::now();
    let mut night = wardrobe.options.night_now();

    legacy_outfit(&wardrobe, &avatars, &mut pack);
    let Pack {
        mut character,
        atlas: mut a,
        mut idle,
        mut wave,
        mut extra,
    } = pack;
    if interactive {
        character.display_name.push_str(" (Pet QA)");
    }
    let mut memory = if result_trial.is_some() {
        ensure!(
            !library.sheets.is_empty(),
            "result trial requires avatar assets"
        );
        Some(Memory::open(
            std::path::Path::new(":memory:"),
            &format!("{}/fixture", character.id),
        )?)
    } else if let Some(q) = &qa {
        Some(q.memory(&character.id)?)
    } else if isolated {
        Some(Memory::open(
            std::path::Path::new(":memory:"),
            if demo { "whale/体验" } else { "test" },
        )?)
    } else {
        Memory::local(&character.id)
            .map_err(|e| report(&format!("本地记忆不可用，本次只播放动画。{e}")))
            .ok()
    };
    if let Some(m) = memory.as_ref() {
        m.db.execute("DELETE FROM forge_pending", [])?;
    }
    let window = create_window(&character, interactive)?;
    let hwnd = window.0;
    if practice || demo || daily_demo || speech_demo {
        // Keep the isolated practice pet away from a running pet's default spot.
        let r = bounds(hwnd);
        unsafe {
            SetWindowPos(
                hwnd,
                null_mut(),
                r.left - (r.right - r.left) - 24,
                r.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        keep_visible(hwnd);
    }
    let mut bubble = crate::presentation::Bubble::new(hwnd)?;
    let mut feeds = if isolated || safe {
        None
    } else {
        match crate::feeds::Hub::open() {
            Ok(h) => Some(h),
            Err(e) => {
                report(&format!("工作来源暂不可用 {e}"));
                None
            }
        }
    };
    let mut work_bubble = crate::presentation::Bubble::new(hwnd)?;
    let mut reminder = crate::presentation::Bubble::new(hwnd)?;
    let mut replay = None;
    if resume_qa {
        runtime.send(Work::Native(Change { op: Manage::Demo }))?;
    }
    let mut cheer: Option<(String, Instant, Reaction)> = None;
    let mut lesson_popup: Option<crate::speech::Speech> = None;
    let mut follower = crate::gesture::Follower::default();
    let mut fast_follow = false;
    let mut panel = Panel::new()?;
    let mut activity = crate::activity::Activity::new()?;
    let mut computer = crate::computer::Computer::new(hwnd)?;
    let computer_test = smoke && std::env::args().any(|a| a == "--computer-test");
    let mut chat = crate::chat::Chat::new()?;
    if !isolated && !safe {
        chat.tools.state = crate::capability::State::load().unwrap_or_default();
    }
    let mut study = crate::study::Study::new()?;
    let mut workshop = crate::forge::Workshop::new()?;
    if !isolated && let Some(m) = monitor.as_mut() {
        m.journal.feedback = Memory::local(&character.id).ok();
    }
    chat.resize(unsafe { GetDpiForWindow(chat.hwnd) }, &a);
    for win in [&mut study.layout, &mut panel.layout, &mut activity.layout] {
        win.resize(unsafe { GetDpiForSystem() });
    }
    chat.switch(&character, &a);
    panel.switch(&character.display_name, "个人");
    if let Some(m) = monitor.as_ref() {
        activity.switch(&character.display_name, m);
    }
    if smoke {
        chat.verify_scale(&a)?;
        panel.verify(memory.as_mut().unwrap())?;
        chat.verify(&character, memory.as_mut().unwrap(), &mut panel)?;
        println!("chat_multiline=ok memory_context=ok");
    }
    if open_workshop {
        workshop.show(memory.as_ref().context("本地记忆不可用")?, "")?;
    }
    if practice {
        computer.show();
    }
    if std::env::args().any(|arg| arg == "--advanced-chat") {
        chat.show();
    }
    if std::env::args().any(|arg| arg == "--activity") {
        activity.show(monitor.as_mut().context("任务监听未连接")?)?;
    }
    let r = bounds(hwnd);
    let before = unsafe { GetForegroundWindow() };
    let mut gpu = unsafe {
        Gpu::new(
            NonZeroIsize::new(hwnd as isize).context("window")?,
            (r.right - r.left) as u32,
            a.w,
            a.h,
            &a.rgba,
        )
    }?;
    println!(
        "{} | window {} {} {} {}",
        gpu.adapter,
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top
    );
    let mut drag: Option<(POINT, RECT, bool)> = None;
    let mut daily = daily::Director::new(Instant::now());
    let mut switching = false;
    let mut wasm_busy = false;
    let mut texture_page = None;
    let mut stroke = daily::Stroke::default();
    let mut head_down = false;
    let mut showcase = daily::Showcase::new(daily_test);
    let mut last_mask = None;
    let mut last_pose = None;
    let mut frames = 0;
    let mut seen = 0u32;
    let mut greeting = (preflight
        || smoke
        || (character.personality.greet_on_launch
            && !night
            && !monitor.as_ref().is_some_and(|m| m.journal.quiet)))
    .then(Instant::now);
    if daily_demo {
        greeting = None;
    }
    let mut auto = greeting.is_some() && !smoke;
    let pack_test = smoke && std::env::args().any(|s| s == "--pack-test");
    let moods_test = smoke && std::env::args().any(|s| s == "--moods-test");
    let mut mood_index = 0;
    let mut poses = 0u32;
    let mut tried = false;
    let mut bow_frames = 0;
    let mut switches = 0;
    let mut repeat = false;
    let mut paused = 0usize;
    let mut last_report = 0;
    let mut probe = 0;
    let mut ticks = 0u32;
    let mut max_error = 0.0f32;
    let mut transitions = 0u32;
    let mut late_ms = 0u128;
    let start = Instant::now();
    unsafe {
        mask(hwnd, &a, wave.sample(0.), r.right - r.left)?;
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        ensure!(
            SetTimer(hwnd, 1, if bench { 10 } else { 33 }, None) != 0,
            "Failed to create timer"
        );
        if speech_demo || std::env::args().any(|s| s == "--chat") {
            chat.simulation = speech_demo;
            chat.open_quick(hwnd, &character.display_name)?;
            if speech_demo {
                let q = chat.quick.as_ref().unwrap();
                crate::panel::put(
                    q.input,
                    if typing_demo {
                        "请写一个 Rust 函数把两个整数相加"
                    } else {
                        "请好好想想，下午该怎么休息？"
                    },
                );
                PostMessageW(q.bar, COMMAND, crate::speech::SUBMIT, 0);
            }
        }
        let mut thinking_frames = 0;
        let mut typed_cells = 0u8;
        let mut typing_after_delta = false;
        let mut partial_frames = 0;
        let mut trial = computer_test
            .then(|| crate::computer::Trial::new(&computer))
            .transpose()?;
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                0 => break,
                -1 => anyhow::bail!("GetMessage failed"),
                _ => {}
            }
            if switching
                && msg.hwnd != hwnd
                && matches!(msg.message, COMMAND | WM_KEYDOWN | WM_CHAR | WM_PASTE)
            {
                continue;
            }
            if computer.intercept(&msg) {
                continue;
            }
            if msg.hwnd != hwnd {
                if matches!(msg.message, WM_KEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN) {
                    daily.touch(Instant::now());
                    interacted = Instant::now();
                }
                if chat.route(&msg) {
                    continue;
                }
                if msg.message == crate::scale::RESCALE {
                    let dpi = msg.wParam as u32;
                    if msg.hwnd == workshop.hwnd {
                        workshop.layout.resize(dpi);
                    } else if msg.hwnd == computer.hwnd() {
                        computer.resize(dpi);
                    } else if msg.hwnd == chat.hwnd {
                        chat.resize(dpi, &a);
                    } else if msg.hwnd == study.hwnd {
                        study.layout.resize(dpi);
                    } else if msg.hwnd == panel.hwnd {
                        panel.layout.resize(dpi);
                    } else if msg.hwnd == activity.hwnd {
                        activity.layout.resize(dpi);
                    }
                } else if msg.message == COMMAND && msg.hwnd == computer.hwnd() {
                    if paused == 0 && !computer_test {
                        computer.command(msg.wParam, msg.lParam as HWND);
                    }
                } else if msg.message == COMMAND && msg.hwnd == workshop.hwnd {
                    if let Some(m) = memory.as_mut()
                        && workshop.handle(m, msg.wParam, msg.lParam as HWND)
                    {
                        chat.refresh_tool(m);
                        if let Some(listener) = monitor.as_mut() {
                            listener.suggested = false;
                            let _ = activity.refresh(listener, true);
                        }
                        if IsWindowVisible(study.hwnd) != 0 {
                            let _ = study.refresh(m);
                        }
                    }
                } else if msg.message == COMMAND
                    && msg.hwnd == study.hwnd
                    && msg.wParam == crate::study::DEVELOP
                {
                    if let Some(m) = memory.as_ref()
                        && let Err(e) = workshop.show(m, &study.request())
                    {
                        report(&e.to_string());
                    }
                } else if msg.message == COMMAND
                    && msg.hwnd == chat.hwnd
                    && msg.wParam == crate::chat::WORKSHOP
                {
                    if let Some(m) = memory.as_ref()
                        && let Err(e) = chat.tool_request().and_then(|q| workshop.show(m, &q))
                    {
                        report(&e.to_string());
                    }
                } else if msg.message == COMMAND && msg.hwnd == study.hwnd {
                    if let Some(m) = memory.as_mut()
                        && study.handle(msg.wParam, m)
                    {
                        chat.invalidate();
                        if let Some(m) = monitor.as_mut() {
                            m.suggested = false;
                            let _ = activity.refresh(m, true);
                        }
                    }
                } else if msg.message == COMMAND
                    && msg.hwnd == activity.hwnd
                    && msg.wParam == crate::activity::FEEDBACK
                {
                    let open = (|| -> Result<()> {
                        let (project, intent) = activity.selection()?;
                        ensure!(
                            project == chat.project,
                            "请先在聊天中切换至项目「{}」，再学习此缺口。",
                            if project.is_empty() {
                                "个人"
                            } else {
                                project
                            }
                        );
                        study.show(
                            memory.as_ref().context("记忆不可用")?,
                            &character.display_name,
                            intent,
                            "",
                            &[],
                        )
                    })();
                    if let Err(e) = open {
                        report(&e.to_string())
                    }
                } else if msg.message == COMMAND
                    && msg.hwnd == chat.hwnd
                    && msg.wParam == crate::chat::STUDY
                {
                    if let Some(m) = memory.as_ref()
                        && let Err(e) = chat.study(&mut study, m, &character.display_name)
                    {
                        report(&e.to_string())
                    }
                } else if msg.message == COMMAND
                    && msg.hwnd == chat.hwnd
                    && msg.wParam == crate::chat::COMPOSE
                {
                    let quiet = wardrobe.options.night_now()
                        || monitor.as_ref().is_some_and(|m| m.journal.quiet);
                    if let Some(m) = memory.as_ref()
                        && let Some(actions) = chat.compose(m, quiet)
                        && !wardrobe.options.night_now()
                    {
                        interacted = Instant::now();
                        if bubble.display("本机", &actions) {
                            greeting = Some(Instant::now());
                            repeat = false;
                            auto = false;
                            special = None;
                        }
                    }
                } else if msg.message == COMMAND
                    && msg.hwnd == chat.hwnd
                    && msg.wParam == crate::chat::QUICK
                {
                    if let Err(e) = chat.open_quick(hwnd, &character.display_name) {
                        report(&e.to_string());
                    }
                } else if msg.message == COMMAND && msg.hwnd == chat.hwnd {
                    if let Some(m) = memory.as_mut() {
                        let previous = chat.project.clone();
                        let waiting = chat.pending_question().is_some();
                        chat.handle(msg.wParam, &character, m, &mut panel, isolated);
                        if !waiting && chat.pending_question().is_some() {
                            daily.ask(Instant::now());
                            greeting = None;
                            special = None;
                            repeat = false;
                            auto = false;
                            interacted = Instant::now();
                        }
                        if previous != chat.project {
                            workshop.close(m);
                            study.close()
                        }
                    }
                } else if msg.message == COMMAND && msg.hwnd == activity.hwnd {
                    if let Some(m) = monitor.as_mut() {
                        activity.handle(msg.wParam, m);
                    }
                } else if msg.message == COMMAND
                    && msg.hwnd == panel.hwnd
                    && msg.wParam == crate::panel::LINK
                {
                    if let Some(m) = memory.as_ref()
                        && let Err(e) = panel.source().and_then(|source| {
                            study.show(m, &character.display_name, "", &source.text, &[source.id])
                        })
                    {
                        report(&e.to_string());
                    }
                } else if msg.message == COMMAND && msg.hwnd == panel.hwnd {
                    if let Some(m) = &mut memory
                        && panel.handle(msg.wParam, m)
                    {
                        chat.invalidate();
                        study.close();
                    }
                } else if chat.composing(msg.hwnd)
                    || IsDialogMessageW(workshop.hwnd, &msg) == 0
                        && IsDialogMessageW(computer.hwnd(), &msg) == 0
                        && IsDialogMessageW(study.hwnd, &msg) == 0
                        && IsDialogMessageW(panel.hwnd, &msg) == 0
                        && IsDialogMessageW(chat.hwnd, &msg) == 0
                        && IsDialogMessageW(activity.hwnd, &msg) == 0
                {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                continue;
            }
            if matches!(
                msg.message,
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | SWITCH | LIFECYCLE
            ) {
                interacted = Instant::now();
                daily.interrupt(interacted);
                stroke = daily::Stroke::default();
            }
            match msg.message {
                LIFECYCLE => {
                    if msg.lParam != 0 {
                        paused |= msg.wParam;
                    } else {
                        paused &= !msg.wParam;
                    }
                    if paused != 0 {
                        computer.locked();
                        if let Some(m) = memory.as_ref() {
                            workshop.close(m);
                        }
                        if drag.take().is_some() {
                            ReleaseCapture();
                        }
                        bubble.hide();
                        KillTimer(hwnd, 1);
                    } else {
                        keep_visible(hwnd);
                        last_pose = None;
                        last_mask = None;
                        fast_follow = false;
                        ensure!(
                            SetTimer(hwnd, 1, if bench { 10 } else { 33 }, None) != 0,
                            "resume timer"
                        );
                    }
                    if lifecycle_test {
                        println!("pause_mask={paused}");
                    }
                }
                WM_LBUTTONDOWN => {
                    head_down = daily::head_at(library.head, msg.lParam, last_pose).is_some();
                    SetCapture(hwnd);
                    drag = Some((cursor(), bounds(hwnd), false));
                }
                WM_MOUSEMOVE if drag.is_some() => {
                    if GetCapture() != hwnd || GetAsyncKeyState(VK_LBUTTON as i32) >= 0 {
                        drag = None;
                        ReleaseCapture();
                        keep_visible(hwnd);
                        continue;
                    }
                    let (p, rect, moved) = drag.as_mut().unwrap();
                    let q = cursor();
                    let dx = q.x - p.x;
                    let dy = q.y - p.y;
                    if dx.abs() + dy.abs() > 4 {
                        *moved = true;
                    }
                    if *moved {
                        SetWindowPos(
                            hwnd,
                            null_mut(),
                            rect.left + dx,
                            rect.top + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                WM_MOUSEMOVE if (!isolated || interactive) && paused == 0 && msg.wParam == 0 => {
                    if stroke.feed(
                        Instant::now(),
                        daily::head_at(library.head, msg.lParam, last_pose),
                    ) {
                        interacted = Instant::now();
                        special = None;
                        greeting = None;
                        repeat = false;
                        auto = false;
                        daily.play(Reaction::Pat, interacted);
                        if interactive {
                            println!("gesture=stroke");
                        }
                        observe(memory.as_ref(), Some(&panel), "轻触");
                    }
                }
                WM_LBUTTONUP => {
                    ReleaseCapture();
                    keep_visible(hwnd);
                    if let Some((_, _, moved)) = drag.take() {
                        let friendly = observe(
                            memory.as_ref(),
                            Some(&panel),
                            if moved { "拖动" } else { "轻触" },
                        );
                        let pat = !moved
                            && head_down
                            && daily::head_at(library.head, msg.lParam, last_pose).is_some();
                        if pat {
                            special = None;
                            auto = false;
                            greeting = None;
                            repeat = false;
                            daily.play(Reaction::Pat, Instant::now());
                        } else if !moved {
                            special = None;
                            auto = false;
                            greeting = Some(Instant::now());
                            repeat = friendly
                                && !night
                                && !monitor.as_ref().is_some_and(|m| m.journal.quiet)
                                && character.personality.repeat_wave_for_frequent_taps;
                        }
                        if interactive {
                            let rect = bounds(hwnd);
                            println!(
                                "gesture={} x={} y={}",
                                if moved {
                                    "drag"
                                } else if pat {
                                    "pat"
                                } else {
                                    "wave"
                                },
                                rect.left,
                                rect.top
                            );
                        }
                    }
                }
                SWITCH => {
                    let id = if msg.wParam == 7 { "maple" } else { "whale" };
                    if !runtime.busy && id != character.id && chat.can_switch() {
                        runtime.avatar(Op::Switch(id.into()), &character.id, avatars.revision)?;
                        switching = true;
                    }
                }
                WM_RBUTTONUP if daily_demo => break,
                WM_RBUTTONUP if demo => {}
                WM_RBUTTONUP if practice => computer.show(),
                WM_RBUTTONUP => {
                    let mut sources = wardrobe::sources(&character.id);
                    if !isolated && character.id == "whale" {
                        let mut generated = crate::studio::generated();
                        generated.append(&mut sources);
                        generated.truncate(16);
                        sources = generated;
                    }
                    let plugins = crate::plugins::available();
                    match menu(
                        hwnd,
                        monitor.as_ref(),
                        &character,
                        wardrobe.options,
                        preview.as_ref(),
                        extra.as_ref().map(|x| x.0.as_str()),
                        (
                            &sources,
                            &plugins,
                            &avatars,
                            (!isolated && !safe).then_some(&chat.tools),
                            feeds.as_mut(),
                        ),
                    ) {
                        19 => {
                            extensions.revoke();
                            if wasm_busy {
                                runtime.revoke();
                                wasm_busy = false;
                            }
                        }
                        id @ (600..=631 | 700..=999) => {
                            let op = if id < 700 {
                                let Some((id, _)) = avatars.profiles.get((id - 600) as usize)
                                else {
                                    continue;
                                };
                                Op::Switch(id.clone())
                            } else {
                                let Some((_, op, _)) =
                                    avatars.items().into_iter().nth((id - 700) as usize)
                                else {
                                    continue;
                                };
                                op
                            };
                            if runtime.busy {
                                continue;
                            }
                            if op.changes_scope() && !chat.can_switch() {
                                continue;
                            }
                            if let Op::Remove(id) = &op
                                && !crate::chat::confirm(
                                    hwnd,
                                    "卸载形象",
                                    &format!(
                                        "卸载 {id} 的已安装版本和回退版本？保留档案、记忆和安装源。使用该形象的档案将显示保底外观。"
                                    ),
                                )
                            {
                                continue;
                            }
                            switching = op.changes_scope();
                            if let Err(e) = runtime.avatar(op, &character.id, avatars.revision) {
                                switching = false;
                                report(&e.to_string());
                            }
                        }
                        20 if job.is_some() => report("动作生成中。完成后会提示预览。"),
                        20 if !isolated && character.id == "whale" => {
                            if crate::chat::confirm(
                                hwnd,
                                "小鲸 · 生成动作",
                                "调用本机 Codex 默认模型的图像工具，将内置小鲸图集与固定动作描述交给模型，生成害羞、困倦、庆祝。使用当前账号额度，具体费用按账号计，无法限制金额。\n\n只提交一次任务，最多等待六分钟，不重试。不会上传聊天或记忆。结果需要分别预览并手动应用。可在动作包菜单停止等待，已发生的用量无法撤销。继续吗？",
                            ) {
                                match crate::studio::Job::start() {
                                    Ok(j) => job = Some(j),
                                    Err(e) => report(&e.to_string()),
                                }
                            }
                        }
                        21 => {
                            job = None;
                        }
                        i @ 200..=215 => {
                            if let Some(id) = plugins.get((i - 200) as usize) {
                                if runtime.busy {
                                    continue;
                                }
                                match extensions
                                    .authorize(id, &character.id, |q| {
                                        crate::chat::confirm(hwnd, "隔离插件授权", q)
                                    })
                                    .and_then(|j| runtime.send(Work::Wasm(j)))
                                {
                                    Ok(()) => wasm_busy = true,
                                    Err(e) => report(&e.to_string()),
                                }
                            }
                        }
                        id @ 45..=49 if !isolated && !safe && !runtime.busy => {
                            let op = match id % 5 {
                                0 => Manage::Install,
                                1 => Manage::Disable,
                                2 => Manage::Enable,
                                3 => Manage::Uninstall,
                                _ => Manage::Demo,
                            };
                            if op != Manage::Demo {
                                let text = match op {
                                    Manage::Disable => "停用后将停止该服务并撤销启动授权。",
                                    Manage::Uninstall => {
                                        "卸载服务程序并保留角色档案、学习记录和安装源。"
                                    }
                                    _ => {
                                        "启用本机原生工作提醒示例，只回放虚构条件。不会接入账号或项目。"
                                    }
                                };
                                if !crate::chat::confirm(hwnd, "工作提醒 · Haiyue 1.0.0", text)
                                {
                                    continue;
                                }
                            }
                            reminder.hide();
                            replay = None;
                            if let Err(e) = runtime.send(Work::Native(Change { op })) {
                                report(&e.to_string());
                            }
                        }
                        id @ 20000..=20066 if !isolated && !safe => {
                            if let Some(db) = memory.as_ref()
                                && let Err(e) = chat.tools.select(id as usize, &db.scope)
                            {
                                report(&format!("{e:#}"));
                            }
                        }
                        id @ 1000.. if !isolated => {
                            work_bubble.hide();
                            if let Some(hub) = feeds.as_mut()
                                && let Err(e) = hub.select(hwnd, id as usize, monitor.as_ref())
                            {
                                report(&format!("工作来源操作失败 {e:#}"));
                            }
                        }
                        33 if !isolated => {
                            chat.local_notice("搜索 关键词 · 打开 https://example.org · 读取网页 · 网页链接 · 后退 · 前进 · 关闭浏览器".into());
                            if let Err(e) = chat.open_quick(hwnd, &character.display_name) {
                                report(&e.to_string());
                            }
                        }
                        18 => computer.show(),
                        22 => {
                            if let Some(m) = memory.as_ref()
                                && let Err(e) = workshop.show(m, "")
                            {
                                report(&e.to_string());
                            }
                        }
                        id @ (23..=27 | 29) => {
                            special = None;
                            auto = false;
                            greeting = None;
                            repeat = false;
                            let action = if id == 29 {
                                Reaction::Typing
                            } else {
                                daily::MENU[(id - 23) as usize].0
                            };
                            daily.play(action, Instant::now());
                        }
                        id @ (10..=12 | 28) => {
                            let mut options = wardrobe.options;
                            match id {
                                10 => options.proactive ^= true,
                                11 => options.night ^= true,
                                28 => options.pause_daily ^= true,
                                _ => options.reduce ^= true,
                            }
                            if let Err(e) = wardrobe.configure(options) {
                                report(&e.to_string());
                            }
                            last_mask = None;
                        }
                        13 => {
                            special = Some(Instant::now());
                            greeting = None;
                            repeat = false;
                        }
                        14 => {
                            if let Some(ref c) = preview {
                                match wardrobe.apply(&character.id, c) {
                                    Ok(()) => preview = None,
                                    Err(e) => report(&e.to_string()),
                                }
                            }
                        }
                        id @ (15..=17 | 100..=115) => {
                            let role = &character.id;
                            let load = match id {
                                15 | 17 => {
                                    if runtime.busy {
                                        continue;
                                    }
                                    if id == 17
                                        && let Err(e) = wardrobe.restore(role, false)
                                    {
                                        report(&e.to_string());
                                        continue;
                                    }
                                    runtime.avatar(Op::Refresh, &character.id, avatars.revision)?;
                                    continue;
                                }
                                16 => wardrobe.restore(role, true).map(|p| (None, p)),
                                _ => Candidate::read_at(&sources[(id - 100) as usize], role)
                                    .map(|(c, p)| (Some(c), p)),
                            };
                            match load {
                                Ok((candidate, p)) => {
                                    preview = candidate;
                                    a = p.atlas;
                                    idle = p.idle;
                                    wave = p.wave;
                                    extra = p.extra;
                                    special = preview.is_some().then(Instant::now);
                                    greeting = None;
                                    repeat = false;
                                    gpu.switch_atlas(&a);
                                    texture_page = None;
                                    chat.portrait(&a);
                                    last_pose = None;
                                    last_mask = None;
                                }
                                Err(e) => report(&format!("未改变当前动作。{e}")),
                            }
                        }
                        5 => {
                            if memory.is_some() {
                                if let Err(e) = chat.open_quick(hwnd, &character.display_name) {
                                    report(&e.to_string());
                                    chat.show();
                                }
                            } else {
                                report("本机记忆不可用，请检查应用数据目录")
                            }
                        }

                        4 => {
                            if let Some(m) = monitor.as_mut() {
                                if let Err(e) = activity.show(m) {
                                    report(&e.to_string());
                                }
                            } else {
                                report("本机任务监听不可用，请检查应用数据目录和当前实例。")
                            }
                        }
                        1 => {
                            special = None;
                            auto = false;
                            observe(memory.as_ref(), Some(&panel), "挥手");
                            repeat = false;
                            greeting = Some(Instant::now());
                        }
                        2 => {
                            if interactive {
                                println!("menu=exit");
                            }
                            break;
                        }
                        3 => {
                            if let Some(m) = &memory {
                                if let Err(e) = panel.show(m) {
                                    report(&e.to_string())
                                }
                            } else {
                                report("本地记忆不可用。")
                            }
                        }
                        _ => {}
                    }
                }
                WM_TIMER => {
                    let mut live = false;
                    let reply = runtime.poll().or_else(|| {
                        let allow = follow_gallery
                            && !switching
                            && avatars.preview.is_none()
                            && preview.is_none()
                            && job.is_none();
                        let screen = runtime.gallery(&character.id, avatars.revision, allow)?;
                        live = true;
                        Some(Ok(View::Avatar(screen)))
                    });
                    if let Some(reply) = reply {
                        switching = false;
                        wasm_busy = false;
                        match reply {
                            Err(e) => {
                                extensions.revoke();
                                if isolated {
                                    return Err(e);
                                }
                                report(&format!("未切换。{e:#}"));
                            }
                            Ok(View::Native(mut state)) => {
                                let demo = state.replay.is_some();
                                if demo {
                                    replay = state.replay.take();
                                }
                                let notice = state.message.clone();
                                chat.tools.state = state;
                                chat.defer_tool_result(notice.clone());
                                if !demo {
                                    bubble.cheer(&notice);
                                }
                            }
                            Ok(View::Action(action)) => match action {
                                1 => {
                                    special = None;
                                    greeting = Some(Instant::now());
                                    auto = false;
                                    repeat = false;
                                }
                                2 if extra.is_some() => {
                                    special = Some(Instant::now());
                                    greeting = None;
                                    repeat = false;
                                }
                                2 => report("需先应用一个含附加动作的动作包。"),
                                _ => {}
                            },
                            Ok(View::Avatar(screen)) => {
                                let Screen {
                                    mut pack,
                                    library: next_library,
                                    menu: next_menu,
                                } = *screen;
                                let changed = character.id != pack.character.id;
                                if changed {
                                    let id = &pack.character.id;
                                    let next = if let Some(q) = &qa {
                                        Some(q.memory(id)?)
                                    } else if isolated {
                                        Some(Memory::open(std::path::Path::new(":memory:"), id)?)
                                    } else {
                                        Memory::local(id).map_err(|e| report(&e.to_string())).ok()
                                    };
                                    if let Some(m) = memory.as_ref() {
                                        workshop.close(m);
                                    }
                                    chat.tools.clear();
                                    if let Some(m) = monitor.as_mut() {
                                        if m.switch(id).is_ok() {
                                            m.journal.feedback = if isolated {
                                                None
                                            } else {
                                                Memory::local(id).ok()
                                            };
                                        } else {
                                            monitor = None;
                                        }
                                    }
                                    job = None;
                                    study.close();
                                    bubble.hide();
                                    memory = next;
                                    if cast_test {
                                        switches += 1;
                                        println!("role={id}");
                                    }
                                }
                                avatars = next_menu;
                                legacy_outfit(&wardrobe, &avatars, &mut pack);
                                Pack {
                                    character,
                                    atlas: a,
                                    idle,
                                    wave,
                                    extra,
                                } = pack;
                                library = next_library;
                                if !live {
                                    special = None;
                                    preview = None;
                                    extensions.revoke();
                                    auto = !cast_test;
                                    repeat = false;
                                    daily = daily::Director::new(Instant::now());
                                    stroke = Default::default();
                                }
                                gpu.switch_atlas(&a);
                                texture_page = None;
                                last_mask = None;
                                last_pose = None;
                                if !live {
                                    greeting = (cast_test
                                        || (!daily_demo
                                            && !night
                                            && !monitor.as_ref().is_some_and(|m| m.journal.quiet)))
                                    .then(Instant::now);
                                }
                                if changed {
                                    crate::panel::put(
                                        hwnd,
                                        &format!("海月 · {}", character.display_name),
                                    );
                                    chat.switch(&character, &a);
                                    panel.switch(&character.display_name, "个人");
                                    if let Some(m) = monitor.as_ref() {
                                        activity.switch(&character.display_name, m);
                                    }
                                } else {
                                    chat.portrait(&a);
                                }
                            }
                        }
                    }
                    chat.tick_extension(memory.as_ref().map(|m| m.scope.as_str()));
                    if chat.poll(&character.display_name, memory.as_ref())
                        && let Some(ref m) = memory
                    {
                        let _ = panel.stats(m);
                    }
                    if let Some(trial) = result_trial.as_mut()
                        && trial.tick(
                            &mut chat,
                            memory.as_ref().context("no fixture memory")?,
                            &character,
                        )?
                    {
                        break;
                    }
                    if typing_test && start.elapsed().as_secs_f32() > 9. {
                        let q = chat.quick.as_ref().unwrap();
                        ensure!(
                            typed_cells == 63
                                && typing_after_delta
                                && !chat.coding()
                                && !q.busy
                                && texture_page != Some(library.sheet(Reaction::Typing))
                                && crate::chat::read(q.rich).contains("2 + 3 = 5"),
                            "typing test incomplete {typed_cells:b}"
                        );
                        println!(
                            "PASS typing role={} cells={typed_cells:06b} opened, both hands, pause, streamed and stopped",
                            character.id
                        );
                        break;
                    }
                    if speech_test {
                        let q = chat.quick.as_ref().unwrap();
                        let body = crate::chat::read(q.rich);
                        if q.busy && body.contains("午后") && !body.contains("继续吧") {
                            partial_frames += 1;
                        }
                        if start.elapsed().as_secs_f32() > 5.2 {
                            let b = bounds(q.bubble);
                            let i = bounds(q.bar);
                            let p = bounds(hwnd);
                            println!(
                                "thinking={thinking_frames} partial={partial_frames} bubble={}x{} bar={}x{} text={body}",
                                b.right - b.left,
                                b.bottom - b.top,
                                i.right - i.left,
                                i.bottom - i.top
                            );
                            ensure!(
                                b.bottom <= p.top
                                    && i.top >= p.bottom
                                    && !q.busy
                                    && thinking_frames > 3
                                    && partial_frames > 0
                                    && body.contains("眼睛")
                                    && body.contains("继续吧")
                                    && !body.contains("**")
                                    && !body.contains("##"),
                                "bubble check failed"
                            );
                            println!(
                                "PASS native speech Markdown, streaming, placement and waiting animation"
                            );
                            break;
                        }
                    }
                    if speech_demo && !chat.quick_open() && IsWindowVisible(chat.hwnd) == 0 {
                        break;
                    }
                    if paused != 0 {
                        continue;
                    }
                    if let Some(m) = memory.as_ref() {
                        workshop.tick(m);
                    }
                    if open_workshop && IsWindowVisible(workshop.hwnd) == 0 {
                        break;
                    }
                    if practice && IsWindowVisible(computer.hwnd()) == 0 {
                        break;
                    }
                    if let Some(j) = job.as_mut() {
                        match j.poll() {
                            Ok(false) => {}
                            status => {
                                job = None;
                                match status {
                                    Ok(_) => report(
                                        "三组新动作已校验。请在动作包菜单中逐个预览「新生成」并选择应用。",
                                    ),
                                    Err(e) => report(&format!("未改变当前动作。{e}")),
                                }
                            }
                        }
                    }
                    let moving = computer.tick(wardrobe.options.reduce);
                    if let Some(trial) = trial.as_mut()
                        && trial.step(&mut computer)?
                    {
                        println!("computer_frames={frames}");
                        break;
                    }
                    night = wardrobe.options.night_now();
                    let quiet = night || monitor.as_ref().is_some_and(|m| m.journal.quiet);
                    bubble.tick(quiet);
                    reminder.tick(quiet && !resume_qa);
                    if let Some(sequence) = replay.as_mut()
                        && sequence.tick(&mut reminder, quiet && !resume_qa, resume_qa)?
                    {
                        replay = None;
                        if resume_qa {
                            ensure!(!reminder.showing());
                            println!(
                                "PASS work.resume native bubble once, replay suppressed, withdrawn"
                            );
                            break;
                        }
                    }
                    if resume_qa {
                        ensure!(start.elapsed().as_secs() < 14, "work demo timeout");
                    }
                    if quiet {
                        repeat = false;
                        if auto {
                            greeting = None;
                        }
                    }
                    if chat.pending_question().is_none()
                        && wardrobe.options.initiate(
                            &character.personality,
                            interacted.elapsed().as_secs(),
                            quiet,
                        )
                        && drag.is_none()
                        && !chat.quick_open()
                        && IsWindowVisible(chat.hwnd) == 0
                        && preview.is_none()
                    {
                        greeting = Some(Instant::now());
                        auto = true;
                        repeat = false;
                        interacted = Instant::now();
                    }
                    if let Some(m) = monitor.as_mut() {
                        if !isolated {
                            m.enable_studio(feeds.as_ref().is_some_and(|h| h.studio_enabled()));
                        }
                        m.scheduled_quiet = night;
                        if m.tick().unwrap_or(false) {
                            auto = true;
                            special = None;
                            interacted = Instant::now();
                            repeat = false;
                            greeting = Some(Instant::now());
                        }
                        if harness_test {
                            for target in m.tasks.list() {
                                ensure!(
                                    target.harness
                                        && target.row.state != crate::tasks::State::Completed
                                );
                                host_states.insert(target.row.state);
                            }
                        }
                        if !quiet && let Some(action) = m.take_show() {
                            if harness_test {
                                host_actions.push(action.clone());
                            }
                            if bubble.display("Harness", &[action]) {
                                auto = true;
                                special = None;
                                greeting = Some(Instant::now());
                                repeat = false;
                            }
                            interacted = Instant::now();
                        }
                        let _ = activity.refresh(m, false);
                    }
                    work_bubble.tick(quiet);
                    if let Some(h) = feeds.as_mut()
                        && let Ok(Some(message)) = h.step(
                            monitor.as_ref(),
                            quiet
                                || work_bubble.showing()
                                || bubble.showing()
                                || reminder.showing()
                                || chat.pending_question().is_some(),
                        )
                    {
                        work_bubble.cheer(&message);
                    }
                    let r = bounds(hwnd);
                    let n = r.right - r.left;
                    let elapsed = if bench {
                        let time = start.elapsed();
                        ensure!(
                            n == 256 && character.id == "whale",
                            "benchmark requires 256px whale"
                        );
                        if ticks == 1800 {
                            if time.as_secs() < 60 {
                                continue;
                            }
                            ensure!(
                                seen == 7
                                    && transitions == 100
                                    && late_ms < 500
                                    && time.as_millis() < 60500,
                                "benchmark timing or sequence mismatch ({transitions}, {late_ms}, {seen})"
                            );
                            println!(
                                "IDLE ms={} samples={ticks} presents={frames} transitions={transitions} error_px={max_error:.6} late_ms={late_ms}",
                                time.as_millis()
                            );
                            break;
                        }
                        let due = Duration::from_secs_f64(f64::from(ticks) / 30.);
                        if time < due {
                            continue;
                        }
                        late_ms = late_ms.max((time - due).as_millis());
                        ticks += 1;
                        due.as_secs_f32()
                    } else {
                        start.elapsed().as_secs_f32()
                    };
                    ensure!(!moods_test || elapsed < 22., "动作预览超时");
                    if moods_test
                        && elapsed > 0.25
                        && (mood_index == 0
                            || special.is_some_and(|s| {
                                extra
                                    .as_ref()
                                    .is_some_and(|e| s.elapsed().as_secs_f32() > e.1.duration + 0.1)
                            }))
                    {
                        if mood_index > 0 {
                            let c = preview.take().context("未预览")?;
                            ensure!(poses & 0b110001 == 0b110001, "预览未播放完整");
                            wardrobe.apply("whale", &c)?;
                            ensure!(
                                wardrobe.load("whale")?.extra.context("未保存")?.0
                                    == crate::studio::MOODS[mood_index - 1].1
                            );
                            println!("preview={} poses={poses:06b} committed", c.name);
                        }
                        if mood_index == 3 {
                            ensure!(
                                wardrobe.restore("whale", true)?.extra.context("restore")?.0
                                    == "困倦"
                            );
                            ensure!(wardrobe.load("whale")?.extra.context("load")?.0 == "困倦");
                            ensure!(wardrobe.restore("whale", false)?.extra.is_none());
                            println!(
                                "PASS 3 previews rollback=sleepy reset=builtin frames={frames}"
                            );
                            break;
                        }
                        let dir = wardrobe::sources("whale")
                            .into_iter()
                            .find(|p| p.ends_with(crate::studio::MOODS[mood_index].0))
                            .context("动作包缺失")?;
                        let (candidate, p) = Candidate::read_at(&dir, "whale")?;
                        preview = Some(candidate);
                        a = p.atlas;
                        idle = p.idle;
                        wave = p.wave;
                        extra = p.extra;
                        gpu.switch_atlas(&a);
                        texture_page = None;
                        last_pose = None;
                        last_mask = None;
                        poses = 0;
                        special = Some(Instant::now());
                        mood_index += 1;
                    }
                    if pack_test && !tried && elapsed > 0.45 {
                        let path = wardrobe::sources(&character.id)
                            .into_iter()
                            .find(|p| p.ends_with("bow"))
                            .context("找不到鞠躬样例")?;
                        let (c, p) = Candidate::read_at(&path, &character.id)?;
                        ensure!(wardrobe.load(&character.id)?.extra.is_none());
                        wardrobe.apply(&character.id, &c)?;
                        ensure!(wardrobe.load(&character.id)?.extra.is_some());
                        a = p.atlas;
                        idle = p.idle;
                        wave = p.wave;
                        extra = p.extra;
                        gpu.switch_atlas(&a);
                        texture_page = None;
                        last_mask = None;
                        last_pose = None;
                        special = Some(Instant::now());
                        tried = true;
                    }
                    if cast_test && switches < 2 && elapsed > 3.1 + switches as f32 * 2.9 {
                        PostMessageW(hwnd, SWITCH, 7 - switches, 0);
                    }
                    let t = greeting
                        .map(|g| g.elapsed().as_secs_f32())
                        .unwrap_or(wave.duration);
                    let now = Instant::now();
                    let active_wave = t < wave.duration || (repeat && t < 2. * wave.duration);
                    let active_pack = special
                        .zip(extra.as_ref())
                        .is_some_and(|(s, (_, clip))| s.elapsed().as_secs_f32() < clip.duration);
                    let blocked = moving || drag.is_some() || active_wave || active_pack;
                    let can_notify = !quiet
                        && !chat.quick_open()
                        && !chat.stream_busy()
                        && IsWindowVisible(chat.hwnd) == 0;
                    if quiet {
                        chat.tools.reaction = None;
                    }
                    let cue = &chat.tools.display;
                    let playing = cue.active;
                    let allowed = !isolated
                        && !playing
                        && chat.pending_question().is_none()
                        && !quiet
                        && !wardrobe.options.pause_daily
                        && preview.is_none()
                        && job.is_none()
                        && !feeds.as_ref().is_some_and(|h| h.busy)
                        && !monitor.as_ref().is_some_and(|m| m.tasks.busy());
                    if can_notify
                        && !blocked
                        && !bubble.showing()
                        && !work_bubble.showing()
                        && !reminder.showing()
                        && let Some((k, msg)) = chat.tools.reaction.take()
                    {
                        bubble.cheer(&msg);
                        cheer = Some((character.id.clone(), now, k));
                    }
                    let amplitude = wardrobe.options.amplitude(&character.personality);
                    // Explicit chat wins over background work. Keep typing through
                    // streamed code, without stealing the controller or a result cue.
                    let writing = chat.coding()
                        || (chat.pending_question().is_none()
                            && !playing
                            && !quiet
                            && (cue.writing
                                || feeds.as_ref().is_some_and(|h| h.editing)
                                || monitor.as_ref().is_some_and(|m| m.tasks.editing())));
                    daily.coding(now, writing, wardrobe.options.reduce);
                    let motion = if drag.is_some() || moving {
                        None
                    } else {
                        cue.target.map(|(h, m)| (h as HWND, m))
                    };
                    // Do not raise system-wide timer resolution or spin when idle.
                    let gesture = follower.follow(hwnd, motion, &library, amplitude, now);
                    if let Some((title, note)) = cue.note.as_ref().filter(|_| can_notify) {
                        if lesson_popup.is_none() {
                            lesson_popup = Some(crate::speech::Speech::new(hwnd)?);
                        }
                        if let Some(popup) = lesson_popup.as_mut() {
                            popup.lesson(title, note);
                        }
                    } else if let Some(popup) = lesson_popup.as_mut() {
                        popup.lesson("", "")
                    }
                    let active = follower.moving(now);
                    if !bench && active != fast_follow {
                        ensure!(
                            SetTimer(hwnd, 1, if active { 12 } else { 33 }, None) != 0,
                            "follow timer"
                        );
                        fast_follow = active;
                    }
                    let sampled = qa
                        .as_ref()
                        .filter(|_| !runtime.busy)
                        .and_then(|q| q.sample(&library))
                        .or_else(|| result_trial.as_ref()?.gallery_pose(&library, elapsed));
                    let reaction = if sampled.is_some() {
                        sampled
                    } else if let Some(cue) = gesture {
                        daily.interrupt(now);
                        interacted = now;
                        Some(cue)
                    } else if !blocked
                        && !playing
                        && !quiet
                        && !wardrobe.options.reduce
                        && let Some(pose) = chat.result_pose(now, &character, &library)
                    {
                        daily.interrupt(now);
                        interacted = now;
                        Some(pose)
                    } else if let Some((owner, at, k)) = &cheer
                        && *owner == character.id
                        && !blocked
                        && can_notify
                        && at.elapsed().as_secs_f32() < library.clip(*k).duration
                    {
                        let t = at.elapsed().as_secs_f32();
                        Some((
                            *k,
                            if matches!(k, Reaction::Win | Reaction::Praise) {
                                library.duel_pose(*k, t, amplitude)
                            } else {
                                library.clip(*k).sample(t)
                            },
                        ))
                    } else if daily_demo {
                        match showcase.step(&character.id, &library, now)? {
                            daily::Step::Frame(k, p) => Some((k, p)),
                            daily::Step::Switch => {
                                PostMessageW(hwnd, SWITCH, 7, 0);
                                continue;
                            }
                            daily::Step::End => break,
                        }
                    } else {
                        daily
                            .update(now, chat.waiting(), blocked, allowed, &library)
                            .or_else(|| {
                                (!blocked)
                                    .then(|| cue.animation(&library, elapsed))
                                    .flatten()
                            })
                    };
                    let page = reaction.map(|(kind, _)| library.sheet(kind));
                    let visible = if let Some(index) = page {
                        library.sheets.get(index).unwrap_or(&a)
                    } else {
                        &a
                    };
                    if page != texture_page {
                        gpu.switch_atlas(visible);
                        texture_page = page;
                        last_pose = None;
                        last_mask = None;
                    }
                    let mut is_idle = bench;
                    let mut pose = if bench {
                        idle.sample(elapsed)
                    } else if let Some((_, p)) = reaction {
                        p
                    } else if moving {
                        wave.sample((elapsed * 1.8) % wave.duration)
                    } else if let (Some(s), Some((_, clip))) = (special, &extra)
                        && s.elapsed().as_secs_f32() < clip.duration
                    {
                        clip.sample(s.elapsed().as_secs_f32())
                    } else if t < wave.duration {
                        wave.sample(t)
                    } else if repeat && t < 2. * wave.duration {
                        wave.sample(t - wave.duration)
                    } else {
                        is_idle = true;
                        idle.sample(elapsed)
                    };
                    if gesture.is_none()
                        && !matches!(reaction, Some((Reaction::Win | Reaction::Praise, _)))
                    {
                        pose.placement[1] *= amplitude;
                    }
                    let marker = (n, pose.uv, (pose.placement[1] * n as f32).round() as i32);

                    if bench && last_pose.is_some_and(|(p, _): (Pose, i32)| p.uv != pose.uv) {
                        transitions += 1;
                    }
                    if (sampled.is_some() || crate::redraw::needed(last_pose, pose, n, is_idle))
                        && gpu.draw(n as u32, pose)?
                    {
                        if sampled.is_some()
                            && let Some(q) = qa.as_mut()
                        {
                            q.presented();
                        }
                        if interactive
                            && last_pose.is_none()
                            && reaction.is_some_and(|(k, _)| k == Reaction::Pat)
                        {
                            println!("presented=pat");
                        }
                        if last_mask != Some(marker) {
                            mask(hwnd, visible, pose, n)?;
                            last_mask = Some(marker);
                        }
                        last_pose = Some((pose, n));
                        if let Some(trial) = result_trial.as_mut() {
                            trial.gallery_frame(&avatars, &character, &a, visible, &library)?;
                            trial.frame(reaction.map(|r| r.0), &character);
                        }
                        if typing_test && reaction.is_some_and(|(k, _)| k == Reaction::Typing) {
                            let cell = (pose.uv[0] * 3.).round() as u8
                                + 3 * (pose.uv[1] * 2.).round() as u8;
                            typed_cells |= 1 << cell;
                            typing_after_delta |= chat.coding() && !chat.waiting();
                        }
                        if speech_test && reaction.is_some_and(|(k, _)| k == Reaction::Think) {
                            thinking_frames += 1;
                        }
                        if daily_demo {
                            showcase.present(pose);
                        }
                        if pack_test && special.is_some_and(|s| s.elapsed().as_secs_f32() < 1.9) {
                            bow_frames += 1;
                        }
                        frames += 1;
                        let cell =
                            (pose.uv[0] * 3.).round() as u32 + 3 * (pose.uv[1] * 2.).round() as u32;
                        seen |= 1 << cell;
                        poses |= 1 << cell;
                        if lifecycle_test {
                            if probe == 0 {
                                for (m, code) in [
                                    (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK),
                                    (WM_POWERBROADCAST, PBT_APMSUSPEND),
                                    (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC),
                                    (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK),
                                ] {
                                    SendMessageW(hwnd, m, code as usize, 0);
                                }
                            } else {
                                ensure!(
                                    n == if probe % 2 == 1 { 384 } else { 256 },
                                    "resize missed"
                                );
                                if probe == 20 {
                                    SendMessageW(hwnd, WM_DISPLAYCHANGE, 0, 0);
                                    let moved = bounds(hwnd);
                                    ensure!(
                                        moved.left >= 0 || GetSystemMetrics(SM_XVIRTUALSCREEN) < 0,
                                        "monitor recovery failed"
                                    );
                                    println!(
                                        "PASS simulated lock/suspend, 10 DPI roundtrips and monitor removal. presented={frames}"
                                    );
                                    break;
                                }
                            }
                            let dpi = if probe % 2 == 0 { 144 } else { 96 };
                            let size = 256 * dpi / 96;
                            let x = if probe == 19 { -2000 } else { 100 };
                            let rect = RECT {
                                left: x,
                                top: 80,
                                right: x + size,
                                bottom: 80 + size,
                            };
                            SendMessageW(
                                hwnd,
                                WM_DPICHANGED,
                                (dpi * 65537) as usize,
                                (&rect as *const RECT) as isize,
                            );
                            probe += 1;
                        }
                    }
                    if let Some(q) = qa.as_mut()
                        && !runtime.busy
                        && last_pose.is_some()
                        && !switching
                    {
                        match q.step(
                            &avatars,
                            &character.id,
                            memory.as_mut().context("QA memory")?,
                            frames,
                        )? {
                            crate::cast_qa::Step::Done => {
                                println!("PASS avatar gpu={frames}");
                                break;
                            }
                            crate::cast_qa::Step::Wait => {}
                            crate::cast_qa::Step::Send(op) => {
                                switching = op.changes_scope();
                                runtime.avatar(op, &character.id, avatars.revision)?;
                            }
                        }
                    }
                    if bench {
                        let (shown, size) = last_pose.context("no frame")?;
                        ensure!(
                            size == n
                                && shown.uv == pose.uv
                                && shown.placement[0] == pose.placement[0]
                                && shown.placement[2..] == pose.placement[2..],
                            "missed frame"
                        );
                        max_error = max_error
                            .max((shown.placement[1] - pose.placement[1]).abs() * n as f32);
                        ensure!(max_error <= 0.125, "idle drift");
                    }
                    if preflight && frames >= 3 {
                        break;
                    }
                    if soak && start.elapsed().as_secs() / 60 > last_report {
                        last_report = start.elapsed().as_secs() / 60;
                        println!("minute={last_report} presented={frames} atlas_mask={seen:06b}");
                        if last_report
                            >= if std::env::args().any(|a| a == "--hour") {
                                61
                            } else {
                                31
                            }
                        {
                            break;
                        }
                    }
                    if smoke
                        && !computer_test
                        && !moods_test
                        && start.elapsed()
                            > Duration::from_secs(if cast_test || harness_test { 8 } else { 5 })
                    {
                        if harness_test {
                            use crate::presentation::{Action, Direction};
                            use crate::tasks::State;
                            println!(
                                "Harness states={host_states:?} shows={} disconnected={}",
                                host_actions.len(),
                                !monitor.as_ref().unwrap().tasks.harness_online()
                            );
                            ensure!(
                                [State::Running, State::Waiting, State::Ended]
                                    .iter()
                                    .all(|s| host_states.contains(s))
                            );
                            ensure!(!monitor.as_ref().unwrap().tasks.harness_online());
                            ensure!(matches!(
                                host_actions.as_slice(),
                                [
                                    Action::Say { .. },
                                    Action::Wave {},
                                    Action::Point {
                                        direction: Direction::Right
                                    }
                                ]
                            ));
                        }
                        if pack_test {
                            ensure!(bow_frames > 12);
                            println!("external_hya=bow frames={bow_frames}");
                        }
                        ensure!(!cast_test || switches == 2, "role test failed");
                        let corner = WindowFromPoint(POINT {
                            x: r.left + 4,
                            y: r.top + 4,
                        }) != hwnd;
                        let center = WindowFromPoint(POINT {
                            x: r.left + n / 2,
                            y: r.top + n / 2,
                        }) == hwnd;
                        println!(
                            "presented={frames} atlas_mask={seen:06b} memory_panel=ok corner_passthrough={corner} body_hit={center} focus_unchanged={}",
                            before == GetForegroundWindow()
                        );
                        ensure!(
                            frames > 10
                                && seen == 63
                                && corner
                                && center
                                && before == GetForegroundWindow(),
                            "smoke failed"
                        );
                        break;
                    }
                }
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
    if let Some(m) = memory.as_ref() {
        workshop.close(m);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_dpi_roundtrips_and_removal() {
        let primary = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let left = RECT {
            left: -2560,
            top: -360,
            right: 0,
            bottom: 1040,
        };
        for _ in 0..10 {
            for (dpi, area) in [(144, left), (96, primary)] {
                let n = 256 * dpi / 96;
                let r = RECT {
                    left: area.right - 50,
                    top: area.bottom - 70,
                    right: area.right - 50 + n,
                    bottom: area.bottom - 70 + n,
                };
                assert_eq!(clamp_origin(r, area), (area.right - n, area.bottom - n));
                if dpi == 144 {
                    assert_eq!(clamp_origin(r, primary), (0, primary.bottom - n));
                }
            }
        }
        assert_eq!(
            clamp_origin(
                RECT {
                    left: -1920,
                    top: -250,
                    right: -1536,
                    bottom: 134
                },
                primary
            ),
            (0, 0)
        );
    }
}

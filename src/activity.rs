use crate::{
    memory::now,
    monitor::Monitor,
    panel::{put, wide},
    tasks::{Packet, Target},
};
use anyhow::{Context, Result, ensure};
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub const FEEDBACK: usize = 117;
const SOUND: usize = 110;
const QUIET: usize = 111;
const ENABLE: usize = 112;
const OPEN: usize = 113;
const ERASE: usize = 114;
const ADD: usize = 115;
const LIST: usize = 116;
pub struct Activity {
    pub hwnd: HWND,
    pub layout: crate::scale::Layout,
    status: HWND,
    tasks: HWND,
    gaps: HWND,
    sound: HWND,
    quiet: HWND,
    enabled: HWND,
    category: HWND,
    input: HWND,
    tip: HWND,
    font: HFONT,
    rows: Vec<Target>,
    groups: Vec<String>,
    last: Instant,
}
impl Drop for Activity {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
        }
    }
}
impl Activity {
    // Panel registers the shared hide-on-close / command forwarding class first.
    pub fn new() -> Result<Self> {
        unsafe {
            let inst = GetModuleHandleW(null());
            let dpi = GetDpiForSystem() as i32;
            let s = |n: i32| n * dpi / 96;
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: s(650),
                bottom: s(535),
            };
            AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi as u32);
            let h = CreateWindowExW(
                0,
                w!("Haiyue.Pet.Memory"),
                w!("小鲸  ·  任务与能力"),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            ensure!(!h.is_null(), "无法创建任务窗口");
            let font = CreateFontW(
                -s(15),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                w!("Microsoft YaHei UI"),
            );
            let add = |class, text, style: u32, id: usize, x, y, width, height| -> Result<HWND> {
                let child = CreateWindowExW(
                    0,
                    class,
                    text,
                    style | WS_CHILD | WS_VISIBLE,
                    s(x),
                    s(y),
                    s(width),
                    s(height),
                    h,
                    id as HMENU,
                    inst,
                    null(),
                );
                ensure!(!child.is_null(), "无法创建任务控件");
                SendMessageW(child, WM_SETFONT, font as usize, 1);
                Ok(child)
            };
            let list =
                WS_BORDER | WS_VSCROLL | WS_TABSTOP | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32;
            let check = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
            let status = add(w!("STATIC"), w!(""), 0, 0, 20, 15, 610, 24)?;
            let tasks = add(w!("LISTBOX"), w!(""), list, LIST, 20, 45, 610, 155)?;
            add(
                w!("BUTTON"),
                w!("回到所选任务"),
                WS_TABSTOP,
                OPEN,
                20,
                210,
                140,
                32,
            )?;
            add(
                w!("BUTTON"),
                w!("学习所选缺口"),
                WS_TABSTOP,
                FEEDBACK,
                169,
                210,
                145,
                32,
            )?;
            let sound = add(
                w!("BUTTON"),
                w!("完成提示音"),
                check,
                SOUND,
                330,
                210,
                138,
                32,
            )?;
            let quiet = add(w!("BUTTON"), w!("免打扰"), check, QUIET, 486, 210, 128, 32)?;
            let enabled = add(
                w!("BUTTON"),
                w!("记录能力缺口（仅本机，保留七天）"),
                check,
                ENABLE,
                20,
                263,
                410,
                30,
            )?;
            add(
                w!("BUTTON"),
                w!("清空记录"),
                WS_TABSTOP,
                ERASE,
                516,
                263,
                114,
                30,
            )?;
            let gaps = add(w!("LISTBOX"), w!(""), list, 120, 20, 302, 610, 115)?;
            let category = add(
                w!("COMBOBOX"),
                w!(""),
                WS_TABSTOP | CBS_DROPDOWNLIST as u32,
                121,
                20,
                431,
                102,
                125,
            )?;
            for k in ["缺工具", "缺动作"] {
                SendMessageW(category, CB_ADDSTRING, 0, wide(k).as_ptr() as isize);
            }
            SendMessageW(category, CB_SETCURSEL, 0, 0);
            let input = add(
                w!("EDIT"),
                w!(""),
                WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
                122,
                135,
                431,
                365,
                27,
            )?;
            add(
                w!("BUTTON"),
                w!("记一笔"),
                WS_TABSTOP,
                ADD,
                516,
                428,
                114,
                32,
            )?;
            let tip = add(
                w!("STATIC"),
                w!("填能力代号，如 image.dimensions 或 pet.shy。请勿填写个人信息。"),
                0,
                0,
                20,
                475,
                610,
                47,
            )?;
            Ok(Self {
                hwnd: h,
                layout: crate::scale::Layout::capture(h, dpi as u32),
                status,
                tasks,
                gaps,
                sound,
                quiet,
                enabled,
                category,
                input,
                tip,
                font,
                rows: vec![],
                groups: vec![],
                last: Instant::now(),
            })
        }
    }
    pub fn show(&mut self, m: &mut Monitor) -> Result<()> {
        self.refresh(m, true)?;
        m.suggested = false;
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
        Ok(())
    }
    pub fn switch(&mut self, name: &str, m: &Monitor) {
        put(self.hwnd, &format!("{name}  ·  任务与能力"));
        put(self.input, "");
        put(self.tip, "已切换角色。任务保持连接，能力记录按角色隔离。");
        self.groups.clear();
        unsafe {
            SendMessageW(self.gaps, LB_RESETCONTENT, 0, 0);
        }
        let _ = self.refresh(m, true);
    }
    pub fn refresh(&mut self, m: &Monitor, force: bool) -> Result<()> {
        unsafe {
            if !force
                && (IsWindowVisible(self.hwnd) == 0
                    || self.last.elapsed() < Duration::from_millis(700))
            {
                return Ok(());
            }
            self.last = Instant::now();
            let rows = m.tasks.list();
            if m.missed_gaps > 0 {
                put(
                    self.tip,
                    &format!(
                        "本次有 {} 条能力缺口未能保存，请检查本地存储。任务监听仍在运行。",
                        m.missed_gaps
                    ),
                );
            }
            let groups = m.journal.list(now())?;
            let studio = if m.tasks.online() {
                "已连接"
            } else {
                "未连接"
            };
            let codex = "见工作卡片";
            put(
                self.status,
                &format!(
                    "AIStudio  {studio}   ·   Codex  {codex}   ·   Harness  {}   ·   {} 项",
                    if m.tasks.harness_online() {
                        "已连接"
                    } else {
                        "未连接"
                    },
                    rows.len()
                ),
            );
            if rows != self.rows || force {
                let selected = self
                    .rows
                    .get(SendMessageW(self.tasks, LB_GETCURSEL, 0, 0) as usize);
                SendMessageW(self.tasks, LB_RESETCONTENT, 0, 0);
                for (i, row) in rows.iter().enumerate() {
                    SendMessageW(
                        self.tasks,
                        LB_ADDSTRING,
                        0,
                        wide(&row.label()).as_ptr() as isize,
                    );
                    if selected.is_some_and(|r| {
                        r.peer == row.peer
                            && r.project == row.project
                            && r.row.id == row.row.id
                            && r.row.session == row.row.session
                            && r.row.turn == row.row.turn
                    }) {
                        SendMessageW(self.tasks, LB_SETCURSEL, i, 0);
                    }
                }
                self.rows = rows;
            }
            if groups != self.groups || force {
                SendMessageW(self.gaps, LB_RESETCONTENT, 0, 0);
                for label in &groups {
                    SendMessageW(self.gaps, LB_ADDSTRING, 0, wide(label).as_ptr() as isize);
                }
                self.groups = groups;
            }
            if force {
                for (c, on) in [
                    (self.sound, m.journal.sound),
                    (self.quiet, m.journal.quiet),
                    (self.enabled, m.journal.enabled),
                ] {
                    SendMessageW(c, BM_SETCHECK, on as usize, 0);
                }
            }
        }
        Ok(())
    }
    pub fn selection(&self) -> Result<(&str, &str)> {
        let index = unsafe { SendMessageW(self.gaps, LB_GETCURSEL, 0, 0) } as usize;
        let row = self
            .groups
            .get(index)
            .context("请先在下方选择一条能力缺口")?;
        let mut parts = row.split(" · ");
        let _ = parts
            .find(|s| matches!(*s, "缺动作" | "缺工具"))
            .context("缺口类型错误")?;
        let intent = parts.next().context("缺少能力代号")?;
        let project = parts
            .next()
            .and_then(|s| s.split_once("  v"))
            .context("缺少项目代号")?
            .0;
        Ok((if project == "local" { "" } else { project }, intent))
    }
    pub fn handle(&mut self, wp: usize, m: &mut Monitor) {
        if let Err(e) = self.action(wp, m) {
            put(self.tip, &e.to_string());
            let _ = self.refresh(m, true);
        }
    }
    fn action(&mut self, wp: usize, m: &mut Monitor) -> Result<()> {
        let id = wp & 65535;
        if wp >> 16 != 0 && !(id == LIST && wp >> 16 == LBN_DBLCLK as usize) {
            return Ok(());
        }
        unsafe {
            let checked = |h| SendMessageW(h, BM_GETCHECK, 0, 0) == 1;
            match id {
                ENABLE | SOUND | QUIET => {
                    m.journal.configure(
                        checked(self.enabled),
                        checked(self.sound),
                        checked(self.quiet),
                    )?;
                    if !m.journal.enabled {
                        m.suggested = false
                    }
                    put(
                        self.tip,
                        "设置已保存在本机。关闭记录后停止新增，已有记录可手动清空。",
                    );
                }
                OPEN | LIST => {
                    let target = self
                        .rows
                        .get(SendMessageW(self.tasks, LB_GETCURSEL, 0, 0) as usize)
                        .context("请先选中一项任务")?;
                    m.navigate(target)?;
                }
                ERASE => {
                    if MessageBoxW(
                        self.hwnd,
                        w!("清空当前角色的全部能力缺口统计？"),
                        w!("确认清空"),
                        MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
                    ) == IDYES
                    {
                        m.journal.clear()?;
                        m.suggested = false;
                        put(self.tip, "已清空能力缺口，个人记忆不受影响。");
                    }
                }
                ADD => {
                    ensure!(m.journal.enabled, "请先开启记录能力缺口。");
                    let mut buf = [0u16; 68];
                    let n = GetWindowTextW(self.input, buf.as_mut_ptr(), buf.len() as i32);
                    let name = String::from_utf16_lossy(&buf[..n as usize]);
                    let reason = if SendMessageW(self.category, CB_GETCURSEL, 0, 0) == 0 {
                        "missing-tool"
                    } else {
                        "missing-action"
                    };
                    let item = serde_json::json!({"source":"gap","v":1,"project":"local","request":SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos().to_string(),"reason":reason,"version":env!("CARGO_PKG_VERSION"),"intent":name.trim()});
                    let p = Packet::parse(&serde_json::to_vec(&item)?)
                        .context("请输入点号分隔的英文能力代号，例如 pet.shy，最多 64 个字符。")?;
                    let suggest = m.journal.record(&p, now())?;
                    put(
                        self.tip,
                        if suggest {
                            "七天内第三次遇到，已标记为建议学习。"
                        } else {
                            "已记录本次需求，未执行任何开发或安装操作。"
                        },
                    );
                    put(self.input, "");
                }
                _ => return Ok(()),
            }
        }
        self.refresh(m, true)
    }
}

use crate::memory::{BUDGET, Item, KINDS, Memory};
use anyhow::{Context, Result, ensure};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub const COMMAND: u32 = WM_APP + 42;
pub const LINK: usize = 19;
const RESET_EVENTS: usize = 18;
const TOPICS: usize = 17;
const UNDO: usize = 16;
const LIST: usize = 30;
const TOGGLE: usize = 10;
const SAVE: usize = 11;
const CHANGE: usize = 12;
const DELETE: usize = 13;
const SEARCH: usize = 14;
const CLEAR: usize = 15;
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub(crate) fn put(h: HWND, s: &str) {
    unsafe {
        SetWindowTextW(h, wide(s).as_ptr());
    }
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: usize, l: isize) -> isize {
    unsafe {
        match m {
            WM_DPICHANGED => {
                if l != 0 {
                    let r = *(l as *const RECT);
                    SetWindowPos(
                        h,
                        null_mut(),
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                PostMessageW(h, crate::scale::RESCALE, w & 65535, 0);
                0
            }
            WM_CLOSE => {
                ShowWindow(h, SW_HIDE);
                0
            }
            WM_COMMAND => {
                PostMessageW(h, COMMAND, w, l);
                0
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let dc = w as HDC;
                SetBkColor(dc, GetSysColor(COLOR_WINDOW));
                SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
                GetSysColorBrush(COLOR_WINDOW) as isize
            }
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}

pub struct Panel {
    pub hwnd: HWND,
    pub layout: crate::scale::Layout,
    list: HWND,
    kind: HWND,
    field: HWND,
    stats: HWND,
    result: HWND,
    toggle: HWND,
    rows: Vec<Item>,
    font: HFONT,
}
impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
        }
    }
}
impl Panel {
    pub fn new() -> Result<Self> {
        unsafe {
            let inst = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: inst,
                lpszClassName: w!("Haiyue.Pet.Memory"),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                ..Default::default()
            };
            RegisterClassW(&class);
            let dpi = GetDpiForSystem() as i32;
            let s = |n: i32| n * dpi / 96;
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut r = RECT {
                left: 0,
                top: 0,
                right: s(550),
                bottom: s(554),
            };
            AdjustWindowRectExForDpi(&mut r, style, 0, 0, dpi as u32);
            let h = CreateWindowExW(
                0,
                class.lpszClassName,
                w!("小鲸的记忆  ·  仅保存在本机"),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                r.right - r.left,
                r.bottom - r.top,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            ensure!(!h.is_null(), "创建记忆窗口失败");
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
            let control =
                |class, text, style: u32, id: usize, x, y, width, height| -> Result<HWND> {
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
                    ensure!(!child.is_null(), "创建控件失败");
                    SendMessageW(child, WM_SETFONT, font as usize, 1);
                    Ok(child)
                };
            let toggle = control(
                w!("BUTTON"),
                w!("记录互动（轻触、拖动和挥手，保留 30 天）"),
                WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                TOGGLE,
                20,
                14,
                380,
                28,
            )?;
            control(
                w!("BUTTON"),
                w!("撤销最近互动"),
                WS_TABSTOP,
                UNDO,
                398,
                12,
                132,
                30,
            )?;
            control(
                w!("BUTTON"),
                w!("同时统计对话话题（仅分类，不留原文）"),
                WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                TOPICS,
                20,
                50,
                374,
                28,
            )?;
            control(
                w!("BUTTON"),
                w!("清除互动"),
                WS_TABSTOP,
                RESET_EVENTS,
                398,
                48,
                132,
                30,
            )?;
            control(
                w!("BUTTON"),
                w!("关联学习"),
                WS_TABSTOP,
                LINK,
                398,
                144,
                132,
                30,
            )?;
            let stats = control(w!("STATIC"), w!(""), 0, 0, 20, 82, 510, 61)?;
            control(
                w!("STATIC"),
                w!("手动保存的记忆   ·   最近 100 条"),
                0,
                0,
                20,
                151,
                360,
                23,
            )?;
            let list = control(
                w!("LISTBOX"),
                w!(""),
                WS_TABSTOP | WS_BORDER | WS_VSCROLL | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
                LIST,
                20,
                180,
                510,
                122,
            )?;
            let kind = control(
                w!("COMBOBOX"),
                w!(""),
                WS_TABSTOP | CBS_DROPDOWNLIST as u32,
                20,
                20,
                315,
                86,
                160,
            )?;
            for k in &KINDS[..4] {
                SendMessageW(kind, CB_ADDSTRING, 0, wide(k).as_ptr() as isize);
            }
            SendMessageW(kind, CB_SETCURSEL, 0, 0);
            let field = control(
                w!("EDIT"),
                w!(""),
                WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
                21,
                115,
                315,
                415,
                26,
            )?;
            SendMessageW(
                field,
                windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT,
                240,
                0,
            );
            for (id, x, label) in [
                (SAVE, 20, w!("新增")),
                (CHANGE, 107, w!("更新所选")),
                (DELETE, 194, w!("删除所选")),
                (SEARCH, 281, w!("试检索")),
                (CLEAR, 450, w!("清空全部")),
            ] {
                control(w!("BUTTON"), label, WS_TABSTOP, id, x, 352, 80, 30)?;
            }
            let result = control(
                w!("EDIT"),
                w!(
                    "输入偏好、事实或事项后点击新增。输入关键词并选择试检索，可查看这一轮会带入的记忆。"
                ),
                WS_BORDER | WS_VSCROLL | (ES_READONLY | ES_MULTILINE | ES_AUTOVSCROLL) as u32,
                22,
                20,
                398,
                510,
                130,
            )?;
            Ok(Self {
                hwnd: h,
                layout: crate::scale::Layout::capture(h, dpi as u32),
                list,
                kind,
                field,
                stats,
                result,
                toggle,
                rows: vec![],
                font,
            })
        }
    }
    pub fn source(&self) -> Result<&Item> {
        self.rows
            .get(unsafe { SendMessageW(self.list, LB_GETCURSEL, 0, 0) } as usize)
            .context("请选择一条记忆")
    }
    pub fn show(&mut self, m: &Memory) -> Result<()> {
        self.refresh(m)?;
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
        Ok(())
    }
    pub fn switch(&mut self, name: &str, project: &str) {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
            SendMessageW(self.list, LB_RESETCONTENT, 0, 0);
        }
        self.rows.clear();
        put(self.hwnd, &format!("{name}的记忆  ·  {project}  ·  仅本机"));
        put(self.field, "");
        put(self.stats, "");
        put(self.result, "");
    }
    pub fn stats(&self, m: &Memory) -> Result<()> {
        let h = m.habit()?;
        put(
            self.stats,
            &format!(
                "30 天记录   轻触 {}   拖动 {}   挥手 {}   对话 {}\r\n{}\r\n{}",
                h.taps,
                h.moves,
                h.waves,
                h.chats,
                if m.enabled()? {
                    h.interest().unwrap_or_default()
                } else {
                    String::new()
                },
                if m.enabled()? {
                    h.summary()
                        .unwrap_or_else(|| "至少四次且有三分之二同类互动时显示倾向。".into())
                } else {
                    "记录和推断已暂停。".into()
                }
            ),
        );
        Ok(())
    }
    fn refresh(&mut self, m: &Memory) -> Result<()> {
        self.rows = m.recent()?;
        self.stats(m)?;
        unsafe {
            SendMessageW(self.toggle, BM_SETCHECK, m.enabled()? as usize, 0);
            let topics = GetDlgItem(self.hwnd, TOPICS as i32);
            SendMessageW(topics, BM_SETCHECK, m.topics_enabled()? as usize, 0);
            windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                topics,
                m.enabled()? as i32,
            );
            SendMessageW(self.list, LB_RESETCONTENT, 0, 0);
            for r in &self.rows {
                SendMessageW(
                    self.list,
                    LB_ADDSTRING,
                    0,
                    wide(&format!("[{}]  {}", r.kind, r.text)).as_ptr() as isize,
                );
            }
        }
        Ok(())
    }
    pub fn handle(&mut self, wp: usize, m: &mut Memory) -> bool {
        self.apply(wp, m).unwrap_or_else(|e| {
            put(self.result, &e.to_string());
            false
        })
    }
    fn apply(&mut self, wp: usize, m: &mut Memory) -> Result<bool> {
        let owner = self.hwnd;
        self.apply_with(wp, m, |title, text| {
            crate::chat::confirm(owner, title, text)
        })
    }
    fn apply_with(
        &mut self,
        wp: usize,
        m: &mut Memory,
        confirm: impl FnOnce(&str, &str) -> bool,
    ) -> Result<bool> {
        unsafe {
            let id = wp & 65535;
            if id == LIST && wp >> 16 != 1 || id != LIST && wp >> 16 != 0 {
                return Ok(false);
            }
            let selected = self
                .rows
                .get(SendMessageW(self.list, LB_GETCURSEL, 0, 0) as usize);
            let mut buf = [0u16; 242];
            let len = GetWindowTextW(self.field, buf.as_mut_ptr(), buf.len() as i32);
            let input = String::from_utf16_lossy(&buf[..len as usize]);
            let category = SendMessageW(self.kind, CB_GETCURSEL, 0, 0) as usize;
            match id {
                LIST => {
                    if let Some(entry) = selected {
                        put(self.field, &entry.text);
                        let i = KINDS
                            .iter()
                            .position(|k| *k == entry.kind)
                            .unwrap_or_default();
                        SendMessageW(self.kind, CB_SETCURSEL, i, 0);
                    }
                    return Ok(false);
                }
                UNDO => m.undo_event()?,
                TOPICS => m.topics(
                    SendMessageW(GetDlgItem(self.hwnd, TOPICS as i32), BM_GETCHECK, 0, 0) == 1,
                )?,
                RESET_EVENTS => {
                    if !confirm("清除互动", "清除本范围全部互动和话题统计？保留手动记忆。")
                    {
                        return Ok(false);
                    }
                    m.reset_events()?;
                }
                TOGGLE => {
                    m.enable(SendMessageW(self.toggle, BM_GETCHECK, 0, 0) == 1)?;
                }
                SAVE | CHANGE => {
                    let old = if id == CHANGE {
                        Some(selected.context("请先选中要修改的记录")?.id)
                    } else {
                        None
                    };
                    m.save(KINDS.get(category).context("请选择分类")?, &input, old)?;
                }
                DELETE => {
                    m.forget(selected.context("请先选中要删除的记录")?.id)?;
                }
                SEARCH => {
                    let v: Vec<Item> =
                        serde_json::from_str(&m.context(&input)?.unwrap_or_else(|| "[]".into()))?;
                    let used = if v.is_empty() {
                        0
                    } else {
                        serde_json::to_vec(&v)?.len()
                    };
                    let lines = v
                        .iter()
                        .map(|x| format!("[{}] {}", x.kind, x.text))
                        .collect::<Vec<_>>()
                        .join("\r\n");
                    put(
                        self.result,
                        &format!(
                            "命中 {} 条    {} / {} 字节\r\n{}",
                            v.len(),
                            used,
                            BUDGET,
                            lines
                        ),
                    );
                    return Ok(false);
                }
                CLEAR => {
                    if !confirm(
                        "确认清空",
                        "删除此范围的记忆、互动统计、已保存组合、学习记录与待开发项并关闭记录？此操作无法撤销。",
                    ) {
                        return Ok(false);
                    }
                    m.clear()?;
                }
                _ => return Ok(false),
            }
            put(self.field, "");
            put(self.result, "已更新本地记忆。");
            if let Err(e) = self.refresh(m) {
                put(self.result, &format!("记忆已更新，刷新失败。{e}"));
            }
            Ok(true)
        }
    }
    pub fn verify(&mut self, m: &mut Memory) -> Result<()> {
        let mut preview = [0u16; 150];
        put(self.field, "桌面主题选浅蓝色");
        ensure!(self.apply(SAVE, m)?);
        for op in [RESET_EVENTS, CLEAR] {
            ensure!(!self.apply_with(op, m, |_, _| false)?);
        }
        put(self.field, "主题");
        ensure!(!self.apply(SEARCH, m)?);
        unsafe {
            GetWindowTextW(self.result, preview.as_mut_ptr(), 150);
        }
        ensure!(
            String::from_utf16_lossy(&preview).contains("浅蓝色"),
            "preview mismatch"
        );
        unsafe {
            SendMessageW(self.list, LB_SETCURSEL, 0, 0);
        }
        self.apply(DELETE, m)?;
        ensure!(m.recent()?.is_empty());
        Ok(())
    }
}

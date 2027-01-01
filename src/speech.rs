//! Native popup pair: a read-only RichEdit bubble and an IME-compatible composer.
use crate::{
    chat::{
        read,
        results::{self, Nav},
    },
    panel::{COMMAND, put, wide},
};
use anyhow::{Result, ensure};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::{GetModuleHandleW, LoadLibraryW},
        UI::{
            Controls::*,
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub const CLOSE: usize = 420;
pub const MORE: usize = 421;
pub const SUBMIT: usize = 422;
const FIELD: usize = 423;
pub const INPUT_CHANGE: usize = FIELD | ((EN_CHANGE as usize) << 16);
const BLUE: u32 = 0xb36536;
const INK: u32 = 0x805438;

// RichEdit 4.1 messages from Richedit.h (not exported by windows-sys).
const EM_REQUESTRESIZE: u32 = WM_USER + 65;
const EM_SETTEXTEX: u32 = WM_USER + 97;
const EM_GETSCROLLPOS: u32 = WM_USER + 221;
const EM_SETSCROLLPOS: u32 = WM_USER + 222;
#[repr(C)]
struct Requested {
    head: NMHDR,
    rect: RECT,
}

unsafe extern "system" fn surface(
    h: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    _: usize,
) -> isize {
    unsafe {
        match msg {
            WM_CLOSE => {
                PostMessageW(h, COMMAND, CLOSE, 0);
                0
            }
            WM_NOTIFY if lp != 0 && (*(lp as *const NMHDR)).code == 0x0701 => {
                let r = (*(lp as *const Requested)).rect;
                SetWindowLongPtrW(h, GWLP_USERDATA, (r.bottom - r.top) as isize);
                0
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                SetTextColor(wp as HDC, INK);
                SetBkColor(wp as HDC, 0xffffff);
                GetStockObject(WHITE_BRUSH) as isize
            }
            WM_ERASEBKGND => {
                let dc = wp as HDC;
                let mut r = RECT::default();
                GetClientRect(h, &mut r);
                FillRect(dc, &r, GetStockObject(WHITE_BRUSH));
                let region = CreateRectRgn(0, 0, 0, 0);
                if GetWindowRgn(h, region) > 0 {
                    let brush = CreateSolidBrush(0xeedac5);
                    FrameRgn(dc, region, brush, 1, 1);
                    DeleteObject(brush);
                }
                DeleteObject(region);
                1
            }
            WM_DRAWITEM if lp != 0 => {
                let d = &*(lp as *const DRAWITEMSTRUCT);
                let dc = d.hDC;
                let mut r = d.rcItem;
                let main = d.CtlID as usize == SUBMIT;
                let down = d.itemState & ODS_SELECTED != 0;
                let bg = if main {
                    if down { 0x90492b } else { BLUE }
                } else if down {
                    0xf6e7dc
                } else {
                    0xffffff
                };
                let b = CreateSolidBrush(bg);
                let old = SelectObject(dc, b);
                let pen = SelectObject(dc, GetStockObject(NULL_PEN));
                let arc = (r.bottom - r.top).max(2);
                RoundRect(dc, r.left, r.top, r.right, r.bottom, arc, arc);
                SelectObject(dc, pen);
                SelectObject(dc, old);
                DeleteObject(b);
                let font = SelectObject(dc, SendMessageW(d.hwndItem, WM_GETFONT, 0, 0) as HGDIOBJ);
                let disabled = d.itemState & ODS_DISABLED != 0 || IsWindowEnabled(d.hwndItem) == 0;
                SetTextColor(
                    dc,
                    if disabled {
                        0xb9ada5
                    } else if main {
                        0xffffff
                    } else {
                        INK
                    },
                );
                SetBkMode(dc, TRANSPARENT as i32);
                let mut label = wide(&read(d.hwndItem));
                DrawTextW(
                    dc,
                    label.as_mut_ptr(),
                    -1,
                    &mut r,
                    DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
                );
                SelectObject(dc, font);
                1
            }
            _ => DefSubclassProc(h, msg, wp, lp),
        }
    }
}

fn bounds(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        GetWindowRect(h, &mut r);
    }
    r
}
fn work(owner: HWND) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(
            MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
            &mut info,
        );
    }
    info.rcWork
}
fn place(h: HWND, x: i32, y: i32, w: i32, height: i32) {
    unsafe {
        SetWindowPos(
            h,
            null_mut(),
            x,
            y,
            w,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}
pub(crate) fn shape(h: HWND, w: i32, height: i32, tail: i32, x: i32, dpi: i32) {
    unsafe {
        let radius = 36 * dpi / 96;
        let region = CreateRoundRectRgn(0, 0, w + 1, height - tail + 1, radius, radius);
        if tail > 0 {
            let mid = x.clamp(radius.max(tail), (w - radius).max(radius));
            let y = height - tail - 2;
            let points = [
                POINT { x: mid - tail, y },
                POINT { x: mid + tail, y },
                POINT { x: mid, y: height },
            ];
            let tri = CreatePolygonRgn(points.as_ptr(), 3, WINDING);
            CombineRgn(region, region, tri, RGN_OR);
            DeleteObject(tri);
        }
        if SetWindowRgn(h, region, 1) == 0 {
            DeleteObject(region);
        }
        InvalidateRect(h, null(), 1);
    }
}
fn pin(x: i32, w: i32, left: i32, right: i32) -> i32 {
    x.clamp(left, (right - w).max(left))
}

pub struct Speech {
    owner: HWND,
    pub bar: HWND,
    pub bubble: HWND,
    pub input: HWND,
    pub rich: HWND,
    title: HWND,
    send: HWND,
    more: HWND,
    close: HWND,
    result_buttons: [HWND; 4],
    nav: Nav,
    literal: bool,
    font: HFONT,
    dpi: i32,
    pub open: bool,
    pub busy: bool,
    restore: Option<(i32, i32, i32)>,
    last: Option<[i32; 8]>,
    text: String,
    heading: String,
}
impl Drop for Speech {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.bar);
            DestroyWindow(self.bubble);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}
impl Speech {
    pub fn new(owner: HWND) -> Result<Self> {
        unsafe {
            ensure!(
                !LoadLibraryW(w!("Msftedit.dll")).is_null(),
                "无法加载 Windows 富文本组件"
            );
            let inst = GetModuleHandleW(null());
            let popup = |name, ex| -> Result<HWND> {
                let h = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | ex,
                    w!("Haiyue.Pet.Memory"),
                    name,
                    WS_POPUP | WS_CLIPCHILDREN,
                    0,
                    0,
                    1,
                    1,
                    owner,
                    null_mut(),
                    inst,
                    null(),
                );
                ensure!(
                    !h.is_null() && SetWindowSubclass(h, Some(surface), 2, 0) != 0,
                    "无法创建聊天浮窗"
                );
                Ok(h)
            };
            let bar = popup(w!("海月 · 消息输入"), 0)?;
            let bubble = popup(w!("海月 · 回复气泡"), WS_EX_NOACTIVATE)?;
            let add = |parent, cls, label, id: usize, style: u32| -> Result<HWND> {
                let h = CreateWindowExW(
                    0,
                    cls,
                    label,
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    1,
                    1,
                    parent,
                    id as HMENU,
                    inst,
                    null(),
                );
                ensure!(!h.is_null(), "无法创建对话控件");
                Ok(h)
            };
            let button = |parent, label, id| {
                add(
                    parent,
                    w!("BUTTON"),
                    label,
                    id,
                    WS_TABSTOP | BS_OWNERDRAW as u32,
                )
            };
            let title = add(bubble, w!("STATIC"), w!(""), 0, 0x80)?;
            let close = button(bubble, w!("×"), CLOSE)?;
            let result_buttons = [
                button(bubble, w!("结果"), results::TOGGLE)?,
                button(bubble, w!("上一条"), results::OLDER)?,
                button(bubble, w!("下一条"), results::NEWER)?,
                button(bubble, w!("清空"), results::CLEAR)?,
            ];
            for handle in result_buttons {
                ShowWindow(handle, SW_HIDE);
            }
            let rich = add(
                bubble,
                w!("RICHEDIT50W"),
                w!(""),
                425,
                WS_VSCROLL | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
            )?;
            SendMessageW(rich, WM_USER + 67, 0, 0xffffff);
            SendMessageW(rich, WM_USER + 69, 0, 0x00040000); // ENM_REQUESTRESIZE
            SendMessageW(rich, EM_SETLIMITTEXT, 131072, 0);
            let input = add(
                bar,
                w!("EDIT"),
                w!(""),
                FIELD,
                WS_TABSTOP | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
            )?;
            SendMessageW(input, EM_SETLIMITTEXT, crate::memory::INPUT_LIMIT, 0);
            ensure!(SetWindowSubclass(input, Some(crate::chat::ime_edit), 1, 1) != 0);
            let send = button(bar, w!("发送"), SUBMIT)?;
            let more = button(bar, w!("更多"), MORE)?;
            Ok(Self {
                owner,
                bar,
                bubble,
                title,
                input,
                rich,
                close,
                result_buttons,
                nav: Nav::default(),
                literal: false,
                send,
                more,
                dpi: 0,
                font: null_mut(),
                open: false,
                busy: false,
                restore: None,
                last: None,
                text: String::new(),
                heading: String::new(),
            })
        }
    }
    pub fn align_editor(&self) {
        unsafe {
            let mut r = RECT::default();
            GetClientRect(self.input, &mut r);
            if SendMessageW(self.input, EM_GETLINECOUNT, 0, 0) <= 1 {
                r.top = 11 * self.dpi / 96;
            }
            SendMessageW(self.input, EM_SETRECT, 0, (&r as *const RECT) as isize);
            SendMessageW(self.input, EM_SCROLLCARET, 0, 0);
            InvalidateRect(self.input, null(), 1);
        }
    }
    // Reuse RichEdit layout without exposing a second chat input or taking focus.
    pub fn lesson(&mut self, title: &str, text: &str) {
        if text.is_empty() {
            if self.open {
                self.hide()
            }
            return;
        }
        let opening = !self.open;
        self.open = true;
        self.display(title, text);
        if opening {
            unsafe {
                ShowWindow(self.close, SW_HIDE);
                ShowWindow(self.bubble, SW_SHOWNOACTIVATE);
            }
        }
    }
    pub fn show(&mut self, draft: &str) {
        unsafe {
            self.open = true;
            self.last = None;
            put(self.input, draft);
            SendMessageW(self.input, EM_SETSEL, usize::MAX, -1);
            let r = bounds(self.owner);
            let a = work(self.owner);
            let lift = r.bottom + 78 * GetDpiForWindow(self.owner) as i32 / 96 - a.bottom;
            if lift > 0 && r.top - lift >= a.top {
                self.restore = Some((r.left, r.top - lift, r.top));
                place(
                    self.owner,
                    r.left,
                    r.top - lift,
                    r.right - r.left,
                    r.bottom - r.top,
                );
            }
            self.position(true);
            ShowWindow(self.bubble, SW_SHOWNOACTIVATE);
            ShowWindow(self.bar, SW_SHOW);
            SetForegroundWindow(self.bar);
            SetFocus(if self.busy { self.send } else { self.input });
        }
    }
    pub fn hide(&mut self) {
        self.open = false;
        unsafe {
            ShowWindow(self.bar, SW_HIDE);
            ShowWindow(self.bubble, SW_HIDE);
        }
        if let Some((x, y, original)) = self.restore.take() {
            let r = bounds(self.owner);
            if (x, y) == (r.left, r.top) && original + r.bottom - r.top <= work(self.owner).bottom {
                place(self.owner, x, original, r.right - r.left, r.bottom - r.top);
            }
        }
    }

    pub fn set_busy(&mut self, busy: bool) {
        if busy == self.busy {
            return;
        }
        self.busy = busy;
        put(self.send, if busy { "停止" } else { "发送" });
        unsafe {
            SendMessageW(self.input, EM_SETREADONLY, busy as usize, 0);
            if !busy && self.open && GetForegroundWindow() == self.bar {
                SetFocus(self.input);
            }
        }
    }
    pub fn navigation(&mut self, nav: Nav) {
        if self.nav == nav {
            return;
        }
        let layout_changed = (self.nav.total == 0) != (nav.total == 0)
            || self.nav.position.is_some() != nav.position.is_some();
        self.nav = nav;
        put(self.result_buttons[0], &nav.label());
        for (id, h) in results::ACTIONS.into_iter().zip(self.result_buttons) {
            let visible = if id == results::TOGGLE {
                nav.total > 0
            } else {
                nav.position.is_some()
            };
            unsafe {
                ShowWindow(h, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
                EnableWindow(h, nav.enabled(id) as i32);
                InvalidateRect(h, null(), 1);
            }
        }
        // Do not reflow the IME editor on badge-only updates.
        if layout_changed && self.dpi != 0 {
            let r = bounds(self.bubble);
            self.place_header(r.right - r.left, self.dpi);
        }
    }
    pub fn showing_plain(&self) -> bool {
        self.literal
    }
    pub fn forget_body(&mut self) {
        self.text.clear();
        self.heading.clear();
        self.literal = false;
        put(self.title, "");
        put(self.rich, "");
        unsafe {
            SendMessageW(self.rich, EM_EMPTYUNDOBUFFER, 0, 0);
        }
    }
    pub fn plain(&mut self, title: &str, text: &str) {
        self.render(title, text, true);
    }
    pub fn display(&mut self, title: &str, text: &str) {
        self.render(title, text, false);
    }
    fn render(&mut self, title: &str, text: &str, literal: bool) {
        if !self.open {
            return;
        }
        if self.heading != title {
            put(self.title, title);
            self.heading = title.to_owned();
        }
        let changed = literal != self.literal || text != self.text;
        if changed {
            unsafe {
                let mut old = POINT::default();
                SendMessageW(
                    self.rich,
                    EM_GETSCROLLPOS,
                    0,
                    (&mut old as *mut POINT) as isize,
                );
                let mut si = SCROLLINFO {
                    cbSize: size_of::<SCROLLINFO>() as u32,
                    fMask: SIF_ALL,
                    ..Default::default()
                };
                let tail = !text.starts_with(&self.text)
                    || GetScrollInfo(self.rich, SB_VERT, &mut si) == 0
                    || si.nPos + si.nPage as i32 >= si.nMax - 3;
                let rtf = if literal {
                    crate::markdown::literal(text)
                } else {
                    crate::markdown::rtf(text)
                };
                let options = [0u32, 0]; // SETTEXTEX: ST_DEFAULT, ANSI RTF with Unicode escapes
                SendMessageW(self.rich, WM_SETREDRAW, 0, 0);
                SendMessageW(
                    self.rich,
                    EM_SETTEXTEX,
                    options.as_ptr() as usize,
                    rtf.as_ptr() as isize,
                );
                self.position(true);
                if literal {
                    SendMessageW(self.rich, WM_VSCROLL, SB_TOP as usize, 0);
                } else if tail {
                    SendMessageW(self.rich, WM_VSCROLL, SB_BOTTOM as usize, 0);
                } else {
                    SendMessageW(
                        self.rich,
                        EM_SETSCROLLPOS,
                        0,
                        (&old as *const POINT) as isize,
                    );
                }
                SendMessageW(self.rich, WM_SETREDRAW, 1, 0);
                InvalidateRect(self.rich, null(), 0);
                self.text = text.to_owned();
                self.literal = literal;
            }
        } else {
            self.position(false);
        }
    }
    fn place_header(&self, width: i32, dpi: i32) {
        let scale = |x: i32| x * dpi / 96;
        let reserve = if self.nav.position.is_some() {
            288
        } else if self.nav.total > 0 {
            148
        } else {
            68
        };
        place(
            self.title,
            scale(15),
            scale(10),
            (width - scale(reserve)).max(1),
            scale(24),
        );
        for (h, (offset, w)) in
            self.result_buttons
                .into_iter()
                .zip([(124, 80), (278, 55), (223, 55), (168, 44)])
        {
            place(h, width - scale(offset), scale(5), scale(w), scale(30));
        }
    }
    pub fn position(&mut self, measure: bool) {
        if !self.open {
            return;
        }
        unsafe {
            let a = work(self.owner);
            let r = bounds(self.owner);
            let dpi = GetDpiForWindow(self.owner).max(72) as i32;
            let scale = |x: i32| x * dpi / 96;
            let width = scale(372).min(a.right - a.left);
            let bar_h = scale(66);
            let cx = (r.left + r.right) / 2;
            let x = pin(cx - width / 2, width, a.left, a.right);
            let y = pin(r.bottom + scale(1), bar_h, a.top, a.bottom);
            let key = [x, y, width, r.top, cx, a.left, a.right, a.top];
            let resize = dpi != self.dpi || self.last.is_none_or(|k| k[2] != width);
            if !measure && !resize && self.last == Some(key) {
                return;
            }
            if resize {
                let f = CreateFontW(
                    -scale(15),
                    0,
                    0,
                    0,
                    500,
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
                for h in [self.send, self.more, self.input, self.title, self.close]
                    .into_iter()
                    .chain(self.result_buttons)
                {
                    SendMessageW(h, WM_SETFONT, f as usize, 1);
                }
                if !self.font.is_null() {
                    DeleteObject(self.font);
                }
                self.font = f;
                self.dpi = dpi;
                place(
                    self.input,
                    scale(16),
                    scale(12),
                    width - scale(147),
                    scale(44),
                );
                place(
                    self.more,
                    width - scale(126),
                    scale(14),
                    scale(50),
                    scale(38),
                );
                place(
                    self.send,
                    width - scale(75),
                    scale(14),
                    scale(63),
                    scale(38),
                );
                self.place_header(width, dpi);
                place(
                    self.close,
                    width - scale(42),
                    scale(5),
                    scale(32),
                    scale(30),
                );
                place(
                    self.rich,
                    scale(16),
                    scale(39),
                    width - scale(32),
                    scale(60),
                );
                self.align_editor();
                shape(self.bar, width, bar_h, 0, 0, dpi);
            }
            if self.last != Some(key) {
                place(self.bar, x, y, width, bar_h);
            }
            SendMessageW(self.rich, EM_REQUESTRESIZE, 0, 0);
            let lines = SendMessageW(self.rich, EM_GETLINECOUNT, 0, 0) as i32;
            let need = (GetWindowLongPtrW(self.bubble, GWLP_USERDATA) as i32)
                .max(scale(lines.clamp(1, 12) * 28));
            let ideal = (need + scale(60)).clamp(scale(90), scale(300));
            let top_space = r.top - a.top;
            let side =
                top_space < scale(150) && (a.right - r.right >= width || r.left - a.left >= width);
            let (bx, by, bh, tail) = if side {
                let edge = if r.left - a.left >= width {
                    r.left - width
                } else {
                    r.right
                };
                (edge, pin(r.top, ideal, a.top, a.bottom), ideal, 0)
            } else if top_space >= scale(96) {
                let h = ideal.min(top_space - scale(10));
                (x, r.top - h - scale(10), h, scale(10))
            } else {
                (
                    x,
                    pin(y + bar_h + scale(6), ideal, a.top, a.bottom),
                    ideal,
                    0,
                )
            };
            let h = bh + tail;
            let old = bounds(self.bubble);
            if self.last != Some(key) || resize || old.bottom - old.top != h {
                place(self.bubble, bx, by, width, h);
                place(
                    self.rich,
                    scale(16),
                    scale(39),
                    width - scale(32),
                    bh - scale(50),
                );
                shape(self.bubble, width, h, tail, cx - bx, dpi);
            }
            self.last = Some(key);
        }
    }
}

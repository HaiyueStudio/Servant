use crate::panel::{put, wide};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant},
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

#[derive(Debug, Clone, Copy, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}
impl Direction {
    pub fn arrow(self) -> &'static str {
        match self {
            Self::Left => "← 左侧",
            Self::Right => "右侧 →",
            Self::Up => "↑ 上方",
            Self::Down => "↓ 下方",
        }
    }
}
#[derive(Debug, Clone, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "tool", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    Say { text: String },
    Wave {},
    Point { direction: Direction },
}
impl Action {
    pub fn validate(&self) -> Result<()> {
        if let Self::Say { text } = self {
            ensure!(!text.trim().is_empty()&&text.chars().count()<=72&&!text.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')),"提示须为单行，限 72 字。");
        }
        Ok(())
    }
    pub fn label(&self) -> String {
        match self {
            Self::Wave {} => "挥手".into(),
            Self::Point { direction } => direction.arrow().into(),
            Self::Say { text } => text.clone(),
        }
    }
}
// A display-only, click-through popup. It cannot activate, navigate, or send input.
pub struct Bubble {
    hwnd: HWND,
    owner: HWND,
    font: HFONT,
    until: Option<Instant>,
    dpi: u32,
    compact: bool,
    outline: Option<(i32, i32, i32, i32)>,
}
impl Bubble {
    pub fn new(owner: HWND) -> Result<Self> {
        Self::create(owner, false)
    }
    fn create(owner: HWND, compact: bool) -> Result<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED
                    | WS_EX_TOPMOST,
                w!("STATIC"),
                w!(""),
                WS_POPUP
                    | 0x0001
                    | 0x0080
                    | if compact {
                        0x0200 /* SS_CENTERIMAGE */
                    } else {
                        WS_BORDER
                    },
                0,
                0,
                0,
                0,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            ensure!(!hwnd.is_null(), "创建桌宠提示失败");
            ensure!(SetLayeredWindowAttributes(hwnd, 0, 247, LWA_ALPHA) != 0);
            Ok(Self {
                hwnd,
                owner,
                font: null_mut(),
                until: None,
                dpi: 0,
                compact,
                outline: None,
            })
        }
    }
    pub fn cheer(&mut self, line: &str) {
        put(self.hwnd, line);
        self.until = Some(Instant::now() + Duration::from_millis(2750));
        self.position();
    }
    #[cfg(test)]
    pub fn text(&self) -> String {
        crate::chat::read(self.hwnd)
    }
    pub fn showing(&self) -> bool {
        self.until.is_some() && unsafe { IsWindowVisible(self.hwnd) != 0 }
    }
    pub fn hide(&mut self) {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
        put(self.hwnd, "");
        self.until = None;
    }
    pub fn tick(&mut self, quiet: bool) {
        if let Some(t) = self.until {
            if quiet || t <= Instant::now() {
                self.hide();
            } else {
                self.position();
            }
        }
    }
    pub fn display(&mut self, source: &str, actions: &[Action]) -> bool {
        let mut wave = false;
        let mut lines = vec![];
        for a in actions {
            if matches!(a, Action::Wave {}) {
                wave = true;
            } else {
                lines.push(a.label());
            }
        }
        if !lines.is_empty() {
            put(
                self.hwnd,
                &format!("{} · 桌宠提示\r\n{}", source, lines.join("  ")),
            );
            self.until = Some(Instant::now() + Duration::from_millis(2800));
            self.position();
        }
        wave
    }
    fn position(&mut self) {
        unsafe {
            let mut r = RECT::default();
            GetWindowRect(self.owner, &mut r);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(
                MonitorFromWindow(self.owner, MONITOR_DEFAULTTONEAREST),
                &mut info,
            ) == 0
            {
                return;
            }
            let area = info.rcWork;
            let dpi = GetDpiForWindow(self.owner);
            let s = |x: i32| x * dpi as i32 / 96;
            if self.dpi != dpi {
                let font = CreateFontW(
                    -s(16),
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
                    wide("Microsoft YaHei UI").as_ptr(),
                );
                SendMessageW(self.hwnd, WM_SETFONT, font as usize, 1);
                if !self.font.is_null() {
                    DeleteObject(self.font);
                }
                self.font = font;
                self.dpi = dpi;
            }
            let width = s(if self.compact { 264 } else { 356 }).min(area.right - area.left);
            let height = s(if self.compact { 60 } else { 136 }).min(area.bottom - area.top);
            let x = ((r.left + r.right - width) / 2).clamp(area.left, area.right - width);
            let y = if r.top - height >= area.top {
                r.top - height
            } else {
                r.bottom.min(area.bottom - height)
            };
            if self.compact {
                let tail = if y < r.top { s(9) } else { 0 };
                let mid = (r.left + r.right) / 2 - x;
                let key = (width, height, tail, mid);
                if self.outline != Some(key) {
                    crate::speech::shape(self.hwnd, width, height, tail, mid, dpi as i32);
                    self.outline = Some(key);
                }
            }
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}
impl Drop for Bubble {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

use super::{FIELD, REPLAY, RUN, STOP};
use crate::{
    panel::{put, wide},
    scale::Layout,
};
use anyhow::{Result, ensure};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_SETLIMITTEXT, HiDpi::*, Input::KeyboardAndMouse::EnableWindow,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub const OPTIONS: [&str; 4] = ["填写测试表单", "模拟外发", "模拟删除", "模拟付费"];
pub struct Form {
    pub hwnd: HWND,
    pub source: HWND,
    pub field: HWND,
    pub kind: HWND,
    pub status: HWND,
    pub layout: Layout,
}
impl Drop for Form {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
impl Form {
    pub fn new() -> Result<Self> {
        unsafe {
            let inst = GetModuleHandleW(null());
            let dpi = GetDpiForSystem();
            let s = |x: i32| x * dpi as i32 / 96;
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut r = RECT {
                right: s(496),
                bottom: s(362),
                ..Default::default()
            };
            AdjustWindowRectExForDpi(&mut r, style, 0, 0, dpi);
            let mut work = RECT::default();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
            let width = r.right - r.left;
            let height = r.bottom - r.top;
            // Reuse the standard panel WndProc (close hides, commands are posted).
            let hwnd = CreateWindowExW(
                0,
                w!("Haiyue.Pet.Memory"),
                w!("海月   /   电脑操作练习"),
                style,
                work.left + (work.right - work.left - width).max(0) / 3,
                work.top + (work.bottom - work.top - height).max(0) / 2,
                width,
                height,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            ensure!(!hwnd.is_null(), "无法创建测试表单");
            let add = |class, text, flags: u32, id: usize, x, y, width, height| -> Result<HWND> {
                let h = CreateWindowExW(
                    0,
                    class,
                    text,
                    WS_CHILD | WS_VISIBLE | flags,
                    s(x),
                    s(y),
                    s(width),
                    s(height),
                    hwnd,
                    id as HMENU,
                    inst,
                    null(),
                );
                ensure!(!h.is_null(), "无法创建测试控件");
                Ok(h)
            };
            let title = add(w!("STATIC"), w!("本机填写练习"), 0, 0, 20, 14, 242, 36)?;
            let font = CreateFontW(
                -s(22),
                0,
                0,
                0,
                700,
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
            SendMessageW(title, WM_SETFONT, font as usize, 0);
            let kind = add(
                w!("COMBOBOX"),
                w!(""),
                WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
                520,
                290,
                16,
                186,
                146,
            )?;
            for label in OPTIONS {
                SendMessageW(kind, CB_ADDSTRING, 0, wide(label).as_ptr() as isize);
            }
            SendMessageW(kind, CB_SETCURSEL, 0, 0);
            add(
                w!("STATIC"),
                w!("仅操作本窗口。模拟项不会发送、删除或付款。"),
                0,
                0,
                20,
                54,
                456,
                24,
            )?;
            add(
                w!("STATIC"),
                w!("准备填写的文字    /    最多 48 字"),
                0,
                0,
                20,
                86,
                456,
                22,
            )?;
            let source = add(
                w!("EDIT"),
                w!("你好，海月！"),
                WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
                521,
                20,
                110,
                456,
                32,
            )?;
            SendMessageW(source, EM_SETLIMITTEXT, 48, 0);
            add(
                w!("STATIC"),
                w!("目标    /    测试表单的回执栏"),
                0,
                0,
                20,
                156,
                456,
                22,
            )?;
            let field = add(
                w!("EDIT"),
                w!(""),
                WS_BORDER | (ES_AUTOHSCROLL | ES_READONLY) as u32,
                FIELD,
                20,
                180,
                456,
                32,
            )?;
            for (id, label, x, width) in [
                (RUN, w!("预览并确认…"), 20, 160),
                (STOP, w!("急停  Esc"), 190, 126),
                (REPLAY, w!("复现上次失配"), 326, 150),
            ] {
                add(w!("BUTTON"), label, WS_TABSTOP, id, x, 230, width, 36)?;
            }
            let status = add(
                w!("STATIC"),
                w!("确认后请暂时松开键鼠。移动鼠标、切换窗口或按键都会中止本次填写。"),
                0,
                0,
                20,
                282,
                456,
                72,
            )?;
            let mut layout = Layout::capture(hwnd, dpi);
            layout.resize(dpi);
            DeleteObject(font);
            EnableWindow(GetDlgItem(hwnd, STOP as i32), 0);
            EnableWindow(GetDlgItem(hwnd, REPLAY as i32), 0);
            Ok(Self {
                hwnd,
                source,
                field,
                kind,
                status,
                layout,
            })
        }
    }
    pub fn show(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
    }
    pub fn mode(&self) -> Option<&'static str> {
        let i = unsafe { SendMessageW(self.kind, CB_GETCURSEL, 0, 0) };
        OPTIONS.get(i as usize).copied()
    }
    pub fn state(&self, running: bool, replay: bool, text: &str) {
        unsafe {
            for h in [self.source, self.kind, GetDlgItem(self.hwnd, RUN as i32)] {
                EnableWindow(h, (!running) as i32);
            }
            EnableWindow(GetDlgItem(self.hwnd, STOP as i32), running as i32);
            EnableWindow(
                GetDlgItem(self.hwnd, REPLAY as i32),
                (replay && !running) as i32,
            );
        }
        put(self.status, text);
    }
}

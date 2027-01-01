//! Rebuild child rectangles from the original layout, never from rounded pixels.
use std::ptr::null_mut;
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};
pub const RESCALE: u32 = WM_APP + 54;
pub struct Layout {
    root: HWND,
    initial: i32,
    size: (i32, i32),
    children: Vec<(HWND, RECT, bool)>,
    fonts: [HFONT; 2],
}
impl Drop for Layout {
    fn drop(&mut self) {
        for h in self.fonts {
            if !h.is_null() {
                unsafe {
                    DeleteObject(h);
                }
            }
        }
    }
}
impl Layout {
    pub fn capture(root: HWND, dpi: u32) -> Self {
        unsafe {
            let mut r = RECT::default();
            GetClientRect(root, &mut r);
            let mut layout = Self {
                root,
                initial: dpi as i32,
                size: (r.right, r.bottom),
                children: vec![],
                fonts: [null_mut(); 2],
            };
            let mut child = GetWindow(root, GW_CHILD);
            while !child.is_null() {
                GetWindowRect(child, &mut r);
                MapWindowPoints(null_mut(), root, (&mut r as *mut RECT).cast(), 2);
                let font = SendMessageW(child, WM_GETFONT, 0, 0) as HFONT;
                let mut desc = LOGFONTW::default();
                GetObjectW(
                    font,
                    size_of::<LOGFONTW>() as i32,
                    (&mut desc as *mut LOGFONTW).cast(),
                );
                layout.children.push((child, r, desc.lfWeight > 500));
                child = GetWindow(child, GW_HWNDNEXT);
            }
            layout
        }
    }
    pub fn resize(&mut self, dpi: u32) -> usize {
        unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(
                MonitorFromWindow(self.root, MONITOR_DEFAULTTONEAREST),
                &mut info,
            );
            let monitor = info.rcWork;
            let style = GetWindowLongW(self.root, GWL_STYLE) as u32;
            let mut border = RECT::default();
            AdjustWindowRectExForDpi(&mut border, style, 0, 0, dpi);
            let dx = border.right - border.left;
            let dy = border.bottom - border.top;
            let limit = |d: i32, base: i32| (d * self.initial / base).max(48);
            let scale = (dpi as i32)
                .min(limit(monitor.right - monitor.left - dx, self.size.0))
                .min(limit(monitor.bottom - monitor.top - dy, self.size.1));
            let s = |n: i32| (n * scale + self.initial / 2) / self.initial;
            let mut current = RECT::default();
            GetWindowRect(self.root, &mut current);
            let width = s(self.size.0) + dx;
            let height = s(self.size.1) + dy;
            let x = current.left.min(monitor.right - width).max(monitor.left);
            let y = current.top.min(monitor.bottom - height).max(monitor.top);
            let fonts = [false, true].map(|heading| {
                CreateFontW(
                    -(if heading { 22 } else { 15 } * scale / 96),
                    0,
                    0,
                    0,
                    if heading { 700 } else { 400 },
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    5,
                    0,
                    w!("Microsoft YaHei UI"),
                )
            });
            SetWindowPos(
                self.root,
                null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            for &(h, b, head) in &self.children {
                SendMessageW(h, WM_SETFONT, fonts[head as usize] as usize, 0);
                SetWindowPos(
                    h,
                    null_mut(),
                    s(b.left),
                    s(b.top),
                    s(b.right) - s(b.left),
                    s(b.bottom) - s(b.top),
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            for old in std::mem::replace(&mut self.fonts, fonts) {
                if !old.is_null() {
                    DeleteObject(old);
                }
            }
            InvalidateRect(self.root, std::ptr::null(), 1);
            (64 * scale / 96) as usize
        }
    }
}

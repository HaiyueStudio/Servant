use super::guard::{Area, Check, Halt, Snapshot};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{
        StationsAndDesktops::*, SystemInformation::GetTickCount64, Threading::GetCurrentThreadId,
    },
    UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub fn area(h: HWND) -> Check<Area> {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(h, &mut r) } == 0 || r.left >= r.right || r.top >= r.bottom {
        return Err(Halt::Scope);
    }
    Ok(Area(r.left, r.top, r.right, r.bottom))
}
pub fn work(h: HWND) -> Check<Area> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONULL), &mut info) } == 0 {
        return Err(Halt::Covered);
    }
    let r = info.rcWork;
    Ok(Area(r.left, r.top, r.right, r.bottom))
}
pub fn place(h: HWND, (x, y): (i32, i32)) -> Check<()> {
    if unsafe {
        SetWindowPos(
            h,
            null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    } == 0
    {
        return Err(Halt::Space);
    }
    Ok(())
}
// GetLastInputInfo also advances when an animated window moves under a
// stationary cursor. Combine physical movement with button and message checks.
pub fn pointer() -> Check<(i32, i32)> {
    let mut p = POINT::default();
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return Err(Halt::Takeover);
    }
    Ok((p.x, p.y))
}
fn active_desktop() -> bool {
    fn name(h: HDESK) -> Option<[u16; 256]> {
        let mut data = [0u16; 256];
        let mut bytes = 0;
        let ok = unsafe {
            GetUserObjectInformationW(h, UOI_NAME, data.as_mut_ptr().cast(), 512, &mut bytes)
        };
        (ok != 0 && bytes > 2).then_some(data)
    }
    unsafe {
        let active = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if active.is_null() {
            return false;
        }
        let current = name(active);
        CloseDesktop(active);
        current.is_some() && current == name(GetThreadDesktop(GetCurrentThreadId()))
    }
}

// Ask just the standard EDIT to paint its client to an in-memory DIB. No
// desktop DC, clipboard, screenshot file or pixels from other windows.
fn fingerprint(edit: HWND) -> Check<u32> {
    unsafe {
        let mut client = RECT::default();
        if GetClientRect(edit, &mut client) == 0
            || !(1..=4096).contains(&client.right)
            || !(1..=512).contains(&client.bottom)
        {
            return Err(Halt::Capture);
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: client.right,
                biHeight: -client.bottom,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Err(Halt::Capture);
        }
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let result = (|| {
            if bitmap.is_null() || bits.is_null() {
                return Err(Halt::Capture);
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() {
                return Err(Halt::Capture);
            }
            let length = (client.right * client.bottom * 4) as usize;
            bits.cast::<u8>().write_bytes(0xa5, length);
            SendMessageW(
                edit,
                WM_PRINTCLIENT,
                dc as usize,
                (PRF_CLIENT | PRF_ERASEBKGND) as isize,
            );
            GdiFlush();
            SelectObject(dc, old);
            let bytes = std::slice::from_raw_parts_mut(bits.cast::<u8>(), length);
            let painted = bytes.iter().any(|x| *x != 0xa5);
            let hash = crc32fast::hash(bytes);
            bytes.fill(0);
            painted.then_some(hash).ok_or(Halt::Capture)
        })();
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        result
    }
}

pub fn unobstructed(root: HWND, edit: HWND, field: Area, travelling_pet: HWND) -> Check<()> {
    unsafe {
        if IsWindowVisible(edit) == 0 || IsIconic(root) != 0 || !work(root)?.contains(field) {
            return Err(Halt::Covered);
        }
        // Test the entire rectangle, including thin overlays missing its centre.
        let mut above = GetWindow(root, GW_HWNDPREV);
        for _ in 0..1024 {
            if above.is_null() {
                break;
            }
            if above != travelling_pet
                && IsWindowVisible(above) != 0
                && IsIconic(above) == 0
                && area(above).is_ok_and(|r| r.intersects(field))
            {
                return Err(Halt::Covered);
            }
            above = GetWindow(above, GW_HWNDPREV);
        }
        if !above.is_null() {
            return Err(Halt::Covered);
        }
        for x in [field.0 + 2, (field.2 + field.0) / 2, field.2 - 3] {
            for y in [field.1 + 2, (field.3 + field.1) / 2, field.3 - 3] {
                let hit = WindowFromPoint(POINT { x, y });
                if hit != edit && (travelling_pet.is_null() || hit != travelling_pet) {
                    return Err(Halt::Covered);
                }
            }
        }
        Ok(())
    }
}
pub fn observe(root: HWND, edit: HWND) -> Check<Snapshot> {
    unsafe {
        let mut owner = 0;
        if GetWindowThreadProcessId(edit, &mut owner) != GetCurrentThreadId()
            || owner != std::process::id()
            || GetParent(edit) != root
            || GetDlgItem(root, super::FIELD as i32) != edit
            || GetWindowThreadProcessId(root, null_mut()) != GetCurrentThreadId()
            || IsWindowEnabled(root) == 0
            || IsWindowEnabled(edit) == 0
        {
            return Err(Halt::Scope);
        }
        if !active_desktop() {
            return Err(Halt::Locked);
        }
        if GetForegroundWindow() != root {
            return Err(Halt::Foreground);
        }
        let dpi = GetDpiForWindow(edit);
        if dpi == 0 || dpi != GetDpiForWindow(root) {
            return Err(Halt::Dpi);
        }
        let form = area(root)?;
        let field = area(edit)?;
        if !form.contains(field) {
            return Err(Halt::Covered);
        }
        unobstructed(root, edit, field, null_mut())?;
        let pixels = fingerprint(edit)?;
        Ok(Snapshot {
            owner,
            root: root as usize,
            edit: edit as usize,
            field,
            form,
            dpi,
            pixels,
            when: GetTickCount64(),
        })
    }
}
pub fn preview(root: HWND, edit: HWND, pet: HWND) -> Check<Snapshot> {
    let hide = area(edit)?.intersects(area(pet)?) && unsafe { IsWindowVisible(pet) } != 0;
    if hide {
        unsafe {
            ShowWindow(pet, SW_HIDE);
        }
    }
    let result = observe(root, edit);
    if hide {
        unsafe {
            ShowWindow(pet, SW_SHOWNOACTIVATE);
        }
    }
    result
}
pub fn check_input(input: (i32, i32)) -> Check<()> {
    if unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } < 0 {
        return Err(Halt::Cancelled);
    }
    if pointer()? != input
        || [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .into_iter()
            .any(|key| unsafe { GetAsyncKeyState(key as i32) } < 0)
    {
        return Err(Halt::Takeover);
    }
    Ok(())
}
pub fn focus(root: HWND) -> Check<()> {
    if unsafe { GetForegroundWindow() } != root {
        return Err(Halt::Foreground);
    }
    Ok(())
}

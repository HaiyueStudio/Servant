use crate::{
    chat::{confirm, read},
    learning::Lesson,
    memory::Memory,
    panel::{put, wide},
};
use anyhow::{Result, ensure};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::EM_SETLIMITTEXT, HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};
const LIST: usize = 411;
const LEARN: usize = 412;
const SKIP: usize = 413;
const FORGET: usize = 414;
const VERIFY: usize = 415;
pub const DEVELOP: usize = 419;
const FIND: usize = 416;

pub struct Study {
    pub hwnd: HWND,
    list: HWND,
    question: HWND,
    answer: HWND,
    tip: HWND,
    rows: Vec<Lesson>,
    basis: Vec<i64>,
    font: HFONT,
    pub layout: crate::scale::Layout,
}
impl Drop for Study {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
        }
    }
}
impl Study {
    pub fn new() -> Result<Self> {
        unsafe {
            let inst = GetModuleHandleW(null());
            let dpi = GetDpiForSystem();
            let s = |x: i32| x * dpi as i32 / 96;
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut r = RECT {
                right: s(560),
                bottom: s(536),
                ..Default::default()
            };
            AdjustWindowRectExForDpi(&mut r, style, 0, 0, dpi);
            let hwnd = CreateWindowExW(
                0,
                w!("Haiyue.Pet.Memory"),
                w!("学习与反馈"),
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
            ensure!(!hwnd.is_null(), "不能创建学习面板");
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
                ensure!(!h.is_null(), "无法创建学习控件");
                SendMessageW(h, WM_SETFONT, font as usize, 1);
                Ok(h)
            };
            add(
                w!("STATIC"),
                w!("学习记录  ·  待开发优先"),
                0,
                0,
                20,
                16,
                376,
                24,
            )?;
            add(
                w!("BUTTON"),
                w!("开发工具…"),
                WS_TABSTOP,
                DEVELOP,
                404,
                9,
                136,
                32,
            )?;
            let list = add(
                w!("LISTBOX"),
                w!(""),
                WS_TABSTOP | WS_BORDER | WS_VSCROLL | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
                LIST,
                20,
                46,
                520,
                120,
            )?;
            add(w!("STATIC"), w!("请求或能力代号"), 0, 0, 20, 183, 500, 24)?;
            let edit = WS_TABSTOP | WS_BORDER;
            let question = add(
                w!("EDIT"),
                w!(""),
                edit | ES_AUTOHSCROLL as u32,
                417,
                20,
                210,
                420,
                30,
            )?;
            SendMessageW(question, EM_SETLIMITTEXT, 512, 0);
            add(w!("BUTTON"), w!("查找"), WS_TABSTOP, FIND, 450, 209, 90, 32)?;
            add(
                w!("STATIC"),
                w!("处理方法    /    只保存你已验证的步骤，请移除隐私信息"),
                0,
                0,
                20,
                254,
                520,
                24,
            )?;
            let answer = add(
                w!("EDIT"),
                w!(""),
                edit | WS_VSCROLL | (ES_WANTRETURN | ES_MULTILINE | ES_AUTOVSCROLL) as u32,
                418,
                20,
                280,
                520,
                130,
            )?;
            SendMessageW(answer, EM_SETLIMITTEXT, 4096, 0);
            for (id, text, x, width) in [
                (LEARN, w!("学一下"), 20, 94),
                (VERIFY, w!("已验证，保存方法"), 124, 158),
                (SKIP, w!("暂不需要"), 292, 114),
                (FORGET, w!("忘掉这条"), 416, 124),
            ] {
                add(w!("BUTTON"), text, WS_TABSTOP, id, x, 426, width, 34)?;
            }
            let tip = add(w!("STATIC"), w!(""), 0, 0, 20, 474, 520, 54)?;
            Ok(Self {
                hwnd,
                list,
                question,
                answer,
                tip,
                font,
                layout: crate::scale::Layout::capture(hwnd, dpi),
                rows: vec![],
                basis: vec![],
            })
        }
    }
    pub fn close(&mut self) {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
            SendMessageW(self.list, LB_RESETCONTENT, 0, 0);
        }
        self.rows.clear();
        self.basis.clear();
        put(self.question, "");
        put(self.answer, "");
        put(self.tip, "");
    }
    pub fn request(&self) -> String {
        read(self.question)
    }
    pub fn refresh(&mut self, m: &Memory) -> Result<()> {
        self.rows = m.lessons()?;
        unsafe {
            SendMessageW(self.list, LB_RESETCONTENT, 0, 0);
            for row in &self.rows {
                SendMessageW(
                    self.list,
                    LB_ADDSTRING,
                    0,
                    wide(&format!(
                        "[{}]  {}",
                        row.state,
                        row.question.replace(['\r', '\n'], " ")
                    ))
                    .as_ptr() as isize,
                );
            }
        }
        Ok(())
    }
    pub fn show(&mut self, m: &Memory, name: &str, q: &str, a: &str, basis: &[i64]) -> Result<()> {
        self.close();
        self.refresh(m)?;
        put(
            self.hwnd,
            &format!(
                "{}  ·  学习与反馈  ·  {}",
                name,
                m.scope.split_once('/').map_or("个人", |p| p.1)
            ),
        );
        if q.encode_utf16().count() <= 512 {
            put(self.question, q);
            if let Some(row) = m.lookup(q)? {
                self.load(row, m)?;
            } else {
                self.basis = basis.to_vec();
                if a.encode_utf16().count() <= 4096 {
                    put(self.answer, a)
                }
                put(
                    self.tip,
                    "「学一下」只将请求加入本地待开发队列。已有可行办法时，编辑上方内容并确认验证。不会自动执行。",
                );
            }
        } else {
            put(self.tip, "请求较长，请输入简短的触发语和处理方法。");
            self.basis = basis.to_vec();
        }
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
        Ok(())
    }
    fn load(&mut self, row: Lesson, m: &Memory) -> Result<()> {
        self.basis = m.sources(&row.question)?;
        put(self.question, &row.question);
        put(self.answer, &row.answer);
        put(
            self.tip,
            &format!("{}  ·  本地复用仅展示文字，不授予任何操作权限。", row.state),
        );
        Ok(())
    }
    pub fn handle(&mut self, wp: usize, m: &mut Memory) -> bool {
        match self.action(wp, m) {
            Ok(changed) => changed,
            Err(e) => {
                put(self.tip, &e.to_string());
                false
            }
        }
    }
    fn action(&mut self, wp: usize, m: &mut Memory) -> Result<bool> {
        if wp & 65535 == LIST && wp >> 16 == LBN_SELCHANGE as usize {
            let i = unsafe { SendMessageW(self.list, LB_GETCURSEL, 0, 0) } as usize;
            if let Some(row) = self.rows.get(i) {
                put(self.question, &row.question);
            } else {
                return Ok(false);
            }
        } else if wp >> 16 != 0 {
            return Ok(false);
        }
        let q = read(self.question);
        let answer = read(self.answer);
        let id = wp & 65535;
        match id {
            FIND | LIST => {
                if let Some(row) = m.lookup(&q)? {
                    self.load(row, m)?
                } else {
                    put(self.answer, "");
                    put(self.tip, "未找到。可以添加这项请求。");
                    self.basis.clear();
                }
                Ok(false)
            }
            LEARN | SKIP | VERIFY | FORGET => {
                ensure!(!q.trim().is_empty(), "先输入请求或选择一条记录");
                let prompt = match id {
                    VERIFY => {
                        ensure!(!answer.trim().is_empty(), "请填写已实际验证的方法");
                        "我已验证此方法可行。保存请求和步骤，覆盖此请求的旧记录？"
                    }
                    LEARN => "将请求加入待开发队列？只保存请求，不保存方法，将替换该请求的旧状态。",
                    SKIP => "仅保留请求用于避免重复建议，移除对应的待开发项和旧方法？",
                    _ => "永久删除这条请求及方法或拒绝记录？",
                };
                if !cfg!(test) && !confirm(self.hwnd, "学习与反馈", prompt) {
                    return Ok(false);
                }
                if id == FORGET {
                    m.unlearn(&q)?
                } else {
                    let solution = match id {
                        VERIFY => Some(answer.as_str()),
                        SKIP => None,
                        _ => Some(""),
                    };
                    let mut sources = m.sources(&q)?;
                    sources.extend_from_slice(&self.basis);
                    sources.sort();
                    sources.dedup();
                    m.feedback(&q, solution, &sources)?;
                }
                let refresh = self.refresh(m);
                put(self.answer, "");
                put(self.question, "");
                self.basis.clear();
                match refresh {
                    Ok(()) => put(self.tip, "本地学习记录已更新。"),
                    Err(e) => put(self.tip, &format!("学习记录已更新，刷新失败。{e}")),
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_feedback_dialog() -> Result<()> {
        let _panel = crate::panel::Panel::new()?;
        let mut panel = Study::new()?;
        let mut m = Memory::open(Path::new(":memory:"), "whale")?;
        use std::path::Path;
        let basis = m.save("事实", "演示目录", None)?;
        put(panel.question, "demo.preview");
        put(panel.answer, "尚未验证");
        panel.basis.push(basis);
        ensure!(panel.action(LEARN, &mut m)?);
        ensure!(panel.rows[0].state == "待开发" && panel.rows[0].answer.is_empty());
        put(panel.question, "demo.preview");
        put(panel.answer, "只展示预览");
        ensure!(panel.action(VERIFY, &mut m)?);
        put(panel.question, "demo.preview");
        panel.action(FIND, &mut m)?;
        ensure!(read(panel.answer) == "只展示预览");
        ensure!(panel.action(SKIP, &mut m)?);
        ensure!(panel.rows[0].state == "已拒绝" && panel.rows[0].answer.is_empty());
        put(panel.question, "demo.preview");
        ensure!(panel.action(FORGET, &mut m)?);
        ensure!(panel.rows.is_empty() && m.sources("demo.preview")?.is_empty());
        Ok(())
    }
}

mod export;
pub(crate) mod result_trial;
pub(crate) mod results;
use crate::{
    conversation::{Effort, Request, Session, Update},
    hya::Atlas,
    links,
    memory::{self, INPUT_LIMIT, Memory},
    panel::{Panel, put, wide},
    roles::Character,
};
use anyhow::{Result, ensure};
use std::time::Instant;
use std::{
    ptr::{null, null_mut},
    sync::mpsc::TryRecvError,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, SystemServices::SS_BITMAP},
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

pub const QUICK: usize = 316;
pub const COMPOSE: usize = 314;
pub const WORKSHOP: usize = 315;
pub const STUDY: usize = 313;
// Let the native EDIT and Windows IME own their composition and candidate UI.
pub(crate) unsafe extern "system" fn ime_edit(
    h: HWND,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    dock: usize,
) -> isize {
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    unsafe {
        match msg {
            WM_PAINT
                if dock == 1
                    && GetWindowTextLengthW(h) == 0
                    && GetPropW(h, w!("Pet.Composition")).is_null() =>
            {
                let result = DefSubclassProc(h, msg, w, l);
                let dc = GetDC(h);
                if !dc.is_null() {
                    let prev = SelectObject(dc, SendMessageW(h, WM_GETFONT, 0, 0) as HGDIOBJ);
                    let mut rect = RECT::default();
                    GetClientRect(h, &mut rect);
                    rect.left += 4;
                    SetBkMode(dc, TRANSPARENT as i32);
                    SetTextColor(dc, 0x997e70);
                    let mut hint = wide("说点什么…");
                    DrawTextW(
                        dc,
                        hint.as_mut_ptr(),
                        -1,
                        &mut rect,
                        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                    );
                    SelectObject(dc, prev);
                    ReleaseDC(h, dc);
                }
                return result;
            }
            WM_IME_STARTCOMPOSITION => {
                SetPropW(h, w!("Pet.Composition"), h);
            }
            WM_IME_ENDCOMPOSITION | WM_KILLFOCUS | WM_NCDESTROY => {
                RemovePropW(h, w!("Pet.Composition"));
                if msg == WM_NCDESTROY {
                    RemoveWindowSubclass(h, Some(ime_edit), id);
                } else if msg == WM_IME_ENDCOMPOSITION {
                    PostMessageW(
                        GetParent(h),
                        crate::panel::COMMAND,
                        INPUT | ((EN_CHANGE as usize) << 16),
                        0,
                    );
                }
            }
            _ => {}
        }
        DefSubclassProc(h, msg, w, l)
    }
}
const NEW: usize = 301;
const USE: usize = 302;
const MEMORY: usize = 303;
const ATTACH: usize = 304;
const DRAFT: usize = 305;
const SEND: usize = 306;
const CANCEL: usize = 307;
const RETRY: usize = 308;
const NOTE: usize = 309;
const INPUT: usize = 310;
const KEEP_TURNS: usize = 12;

pub(crate) fn read(h: HWND) -> String {
    unsafe {
        let mut data = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        let n = GetWindowTextW(h, data.as_mut_ptr(), data.len() as i32);
        String::from_utf16_lossy(&data[..n as usize])
    }
}
pub(crate) fn confirm(h: HWND, title: &str, text: &str) -> bool {
    unsafe {
        MessageBoxW(
            h,
            wide(text).as_ptr(),
            wide(title).as_ptr(),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
    }
}

pub struct Chat {
    pub tools: crate::extensions::Hub,
    browser: crate::browser::Tools,
    pub quick: Option<crate::speech::Speech>,
    stream: crate::markdown::Reveal,
    notice: String,
    level: Effort,
    pub simulation: bool,
    pub hwnd: HWND,
    pub layout: crate::scale::Layout,
    title: HWND,
    subtitle: HWND,
    portrait: HWND,
    picture: HBITMAP,
    output: HWND,
    input: HWND,
    scope: HWND,
    attach: HWND,
    status: HWND,
    font: HFONT,
    heading: HFONT,
    side: usize,
    session: Option<Session>,
    pub project: String,
    user: String,
    history: String,
    results: results::Tray,
    export: export::State,
    result_pane: HWND,
    result_label: HWND,
    feedback: Option<Instant>,
    turns: usize,
    tokens: usize,
    mapped: bool,
    metered: usize,
    last_answer: String,
    sources: Vec<i64>,
    reuse: bool,
    used: usize,
    pending: bool,
    coding: bool,
    retry: bool,
    submitted: bool,
}
impl Drop for Chat {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
            DeleteObject(self.heading);
            if !self.picture.is_null() {
                DeleteObject(self.picture);
            }
        }
    }
}

impl Chat {
    pub fn new() -> Result<Self> {
        unsafe {
            let inst = GetModuleHandleW(null());
            let dpi = GetDpiForSystem();
            let s = |x: i32| x * dpi as i32 / 96;
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: s(606),
                bottom: s(594),
            };
            AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi);
            let h = CreateWindowExW(
                0,
                w!("Haiyue.Pet.Memory"),
                w!("海月 · 对话"),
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
            ensure!(!h.is_null(), "无法创建聊天窗口");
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
            let heading = CreateFontW(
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
            let add = |class, text, flags: u32, id: usize, x, y, w, hgt| -> Result<HWND> {
                let c = CreateWindowExW(
                    0,
                    class,
                    text,
                    WS_CHILD | WS_VISIBLE | flags,
                    s(x),
                    s(y),
                    s(w),
                    s(hgt),
                    h,
                    id as HMENU,
                    inst,
                    null(),
                );
                ensure!(!c.is_null(), "无法创建聊天控件");
                SendMessageW(c, WM_SETFONT, font as usize, 1);
                Ok(c)
            };
            let btn = |id, text, x, y, w| add(w!("BUTTON"), text, WS_TABSTOP, id, x, y, w, 33);
            let portrait = add(w!("STATIC"), w!(""), SS_BITMAP, 0, 20, 16, 64, 64)?;
            let title = add(w!("STATIC"), w!(""), 0x80, 0, 98, 19, 249, 32)?;
            SendMessageW(title, WM_SETFONT, heading as usize, 1);
            let subtitle = add(w!("STATIC"), w!(""), 0, 0, 98, 54, 370, 24)?;
            btn(results::TOGGLE, w!("结果 0"), 353, 9, 121)?;
            let result_label = add(w!("STATIC"), w!(""), 0x80, 0, 98, 54, 145, 24)?;
            btn(results::OLDER, w!("上一条"), 247, 48, 73)?;
            btn(results::NEWER, w!("下一条"), 325, 48, 73)?;
            btn(results::CLEAR, w!("清空"), 403, 48, 71)?;
            btn(NEW, w!("新对话"), 484, 9, 102)?;
            btn(QUICK, w!("气泡聊天"), 484, 48, 102)?;
            add(w!("STATIC"), w!("项目代号"), 0, 0, 20, 99, 72, 25)?;
            let scope = add(
                w!("EDIT"),
                w!(""),
                WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                311,
                96,
                96,
                154,
                28,
            )?;
            SendMessageW(scope, EM_SETLIMITTEXT, 96, 0);
            btn(USE, w!("切换"), 260, 93, 72)?;
            add(
                w!("BUTTON"),
                w!("工具工坊…"),
                WS_TABSTOP,
                WORKSHOP,
                345,
                93,
                130,
                32,
            )?;
            btn(MEMORY, w!("管理记忆"), 493, 93, 93)?;
            let edit = WS_TABSTOP | WS_BORDER | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL) as u32;
            let output = add(
                w!("EDIT"),
                w!(""),
                edit | ES_READONLY as u32,
                312,
                20,
                141,
                566,
                187,
            )?;
            SendMessageW(output, EM_SETLIMITTEXT, 100000, 0);
            let result_pane = add(
                w!("EDIT"),
                w!(""),
                edit | ES_READONLY as u32,
                430,
                20,
                141,
                566,
                187,
            )?;
            SendMessageW(result_pane, EM_SETLIMITTEXT, 65536, 0);
            for id in results::ACTIONS {
                let button = GetDlgItem(h, id as i32);
                EnableWindow(button, 0);
                if id != results::TOGGLE {
                    ShowWindow(button, SW_HIDE);
                }
            }
            ShowWindow(result_pane, SW_HIDE);
            ShowWindow(result_label, SW_HIDE);
            let attach = add(
                w!("BUTTON"),
                w!("附带记忆（发送前预览）"),
                WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                ATTACH,
                20,
                342,
                188,
                29,
            )?;
            btn(export::OPEN, w!("另存回复"), 214, 340, 94)?;
            btn(COMPOSE, w!("组合动作"), 317, 340, 119)?;
            btn(NOTE, w!("把输入记为偏好"), 446, 340, 140)?;
            let input = add(
                w!("EDIT"),
                w!(""),
                edit | ES_WANTRETURN as u32,
                INPUT,
                20,
                385,
                566,
                90,
            )?;
            SendMessageW(input, EM_SETLIMITTEXT, INPUT_LIMIT, 0);
            ensure!(
                windows_sys::Win32::UI::Shell::SetWindowSubclass(input, Some(ime_edit), 1, 0) != 0,
                "无法初始化中文输入"
            );
            btn(DRAFT, w!("打开 Codex 草稿"), 20, 488, 153)?;
            btn(STUDY, w!("学习与反馈"), 183, 488, 111)?;
            btn(RETRY, w!("重试"), 304, 488, 72)?;
            btn(CANCEL, w!("取消"), 386, 488, 72)?;
            btn(SEND, w!("发送到 Codex"), 468, 488, 118)?;
            let status = add(w!("STATIC"), w!(""), 0, 0, 20, 536, 566, 50)?;
            export::add_controls(add)?;
            let val = Self {
                tools: Default::default(),
                browser: Default::default(),
                quick: None,
                stream: Default::default(),
                notice: String::new(),
                level: Effort::Quick,
                simulation: false,
                hwnd: h,
                layout: crate::scale::Layout::capture(h, dpi as u32),
                title,
                subtitle,
                portrait,
                picture: null_mut(),
                font,
                heading,
                side: s(64) as usize,
                output,
                input,
                scope,
                attach,
                status,
                session: None,
                project: String::new(),
                user: String::new(),
                history: String::new(),
                results: Default::default(),
                export: Default::default(),
                result_pane,
                result_label,
                feedback: None,
                turns: 0,
                tokens: 0,
                mapped: false,
                metered: 0,
                last_answer: String::new(),
                sources: vec![],
                reuse: false,
                used: 0,
                pending: false,
                coding: false,
                retry: false,
                submitted: false,
            };
            val.controls();
            Ok(val)
        }
    }
    pub fn composing(&self, hwnd: HWND) -> bool {
        (hwnd == self.input || self.export.open())
            && unsafe { !GetPropW(hwnd, w!("Pet.Composition")).is_null() }
    }
    pub fn show(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
            SetFocus(if self.export.open() {
                GetDlgItem(self.hwnd, export::BODY as i32)
            } else {
                self.input
            });
        }
    }
    fn controls(&self) {
        self.export_button();
        unsafe {
            for id in [
                NEW, COMPOSE, WORKSHOP, STUDY, USE, MEMORY, ATTACH, DRAFT, SEND, INPUT, NOTE, 311,
            ] {
                EnableWindow(GetDlgItem(self.hwnd, id as i32), (!self.pending) as i32);
            }
            EnableWindow(GetDlgItem(self.hwnd, CANCEL as i32), self.pending as i32);
            EnableWindow(
                GetDlgItem(self.hwnd, RETRY as i32),
                (!self.pending && self.retry) as i32,
            );
        }
    }
    pub fn pending_question(&self) -> Option<&str> {
        self.pending.then_some(&self.user)
    }
    pub fn can_switch(&self) -> bool {
        if self.pending {
            put(self.status, "请先等待回复或取消当前请求。");
            if !self.quick_open() {
                self.show();
            }
            return false;
        }
        (self.turns == 0
            && read(self.input).is_empty()
            && !self
                .quick
                .as_ref()
                .is_some_and(|q| q.open && !read(q.input).is_empty()))
            || confirm(
                self.hwnd,
                "切换对话范围",
                "切换会结束临时会话并清空当前输入。确认继续？",
            )
    }
    pub fn switch(&mut self, c: &Character, a: &Atlas) {
        self.tools.clear();
        self.project.clear();
        put(self.scope, "");
        self.reset(true);
        self.identify(c);
        self.portrait(a);
    }
    pub fn resize(&mut self, dpi: u32, a: &Atlas) {
        self.side = self.layout.resize(dpi);
        self.portrait(a);
    }
    pub fn compose(&self, m: &Memory, quiet: bool) -> Option<Vec<crate::presentation::Action>> {
        let result = (|| {
            ensure!(!self.pending && !quiet, "正在等待回复或免打扰已开启。");
            self.check_project()?;
            crate::flows::review(self.hwnd, m, &read(self.input))
        })();
        match result {
            Ok(actions) => {
                put(self.status, "已在本机运行。没有向模型发送请求。");
                Some(actions)
            }
            Err(e) => {
                put(self.status, &e.to_string());
                None
            }
        }
    }
    pub fn refresh_tool(&self, m: &Memory) {
        let reusable = crate::forge::available(m, &m.scope, &read(self.input));
        put(
            unsafe { GetDlgItem(self.hwnd, WORKSHOP as i32) },
            if reusable {
                "复用归档工具…"
            } else {
                "工具工坊…"
            },
        );
    }
    pub fn tool_request(&self) -> Result<String> {
        self.check_project()?;
        Ok(read(self.input))
    }
    pub fn study(&self, panel: &mut crate::study::Study, m: &Memory, name: &str) -> Result<()> {
        self.check_project()?;
        let input = read(self.input);
        if input.trim().is_empty() {
            panel.show(m, name, &self.user, &self.last_answer, &self.sources)
        } else {
            panel.show(m, name, &input, "", &[])
        }
    }
    pub fn portrait(&mut self, a: &Atlas) {
        let mut pixels = vec![0u32; self.side * self.side];
        for y in 0..self.side {
            for x in 0..self.side {
                let idx = ((y * 512 / self.side) * a.w as usize + x * 512 / self.side) * 4;
                let p = &a.rgba[idx..idx + 4];
                let bg = 255 - p[3] as u32;
                pixels[y * self.side + x] = 0xff000000
                    | ((p[0] as u32 + bg) << 16)
                    | ((p[1] as u32 + bg) << 8)
                    | (p[2] as u32 + bg);
            }
        }
        unsafe {
            let bmp = CreateBitmap(
                self.side as i32,
                self.side as i32,
                1,
                32,
                pixels.as_ptr().cast(),
            );
            if !bmp.is_null() {
                SendMessageW(
                    self.portrait,
                    STM_SETIMAGE,
                    IMAGE_BITMAP as usize,
                    bmp as isize,
                );
                if !self.picture.is_null() {
                    DeleteObject(self.picture);
                }
                self.picture = bmp;
            }
        }
    }
    fn identify(&self, c: &Character) {
        let scope = if self.project.is_empty() {
            "个人".to_string()
        } else {
            format!("项目 {}", self.project)
        };
        put(
            self.hwnd,
            &format!("海月  ·  与{}对话  ·  {scope}", c.display_name),
        );
        put(self.title, &format!("{}   ·   {}", c.display_name, scope));
        put(
            self.subtitle,
            "Codex 临时会话    /    仅文字    /    不执行工具",
        );
        put(
            self.output,
            &if c.id == "maple" {
                "小枫\r\n慢慢来。今天想一起理清哪件事？".to_string()
            } else {
                format!("{}\r\n我在！今天想聊点什么？", c.display_name)
            },
        );
    }
    pub fn invalidate(&mut self) {
        self.reset(false);
        self.notice = "记忆或授权已变更，已结束旧会话。".into();
        put(
            self.status,
            "记忆或授权已变更，已结束旧会话。下次发送时会重新检索。",
        );
    }
    fn reset(&mut self, discard: bool) {
        self.close_draft();
        self.export = Default::default();
        // Drop the previous view, links and read receiver together. Late sends have no listener.
        if discard {
            self.browser.clear_scope();
        }
        self.session = None;
        self.user.clear();
        self.notice.clear();
        self.stream = Default::default();
        self.level = Effort::Quick;
        if let Some(q) = self.quick.as_mut() {
            q.set_busy(false);
            if discard {
                put(q.input, "");
            }
        }
        self.history.clear();
        self.results = Default::default();
        self.feedback = None;
        if let Some(q) = self.quick.as_mut() {
            q.forget_body();
        }
        self.turns = 0;
        self.tokens = 0;
        self.mapped = false;
        self.metered = 0;
        self.sources.clear();
        self.last_answer.clear();
        self.reuse = false;
        self.used = 0;
        self.retry = false;
        self.pending = false;
        self.submitted = false;
        self.refresh_results();
        put(self.output, "");
        if discard {
            put(self.input, "");
            unsafe {
                SendMessageW(self.attach, BM_SETCHECK, 0, 0);
            }
        }
        put(
            self.status,
            "回车换行。草稿由你在客户端手动提交，直接发送会使用当前 Codex 账号。",
        );
        put(unsafe { GetDlgItem(self.hwnd, STUDY as i32) }, "学习与反馈");
        self.controls();
    }
    fn check_project(&self) -> Result<()> {
        ensure!(
            read(self.scope).trim() == self.project,
            "项目代号已修改，请先点击「切换」。"
        );
        Ok(())
    }
    pub fn handle(
        &mut self,
        wp: usize,
        c: &Character,
        m: &mut Memory,
        panel: &mut Panel,
        isolated: bool,
    ) {
        if let Err(e) = self.action(wp, c, m, panel, isolated) {
            self.leave_results();
            self.notice = e.to_string();
            put(self.status, &self.notice);
        }
    }
    fn action(
        &mut self,
        id: usize,
        c: &Character,
        m: &mut Memory,
        panel: &mut Panel,
        isolated: bool,
    ) -> Result<()> {
        if self.export.open() || id == export::OPEN {
            if matches!(id & 65535, export::TITLE | export::BODY) && id >> 16 == EN_CHANGE as usize
            {
                self.draft_status();
                return Ok(());
            }
            if matches!(
                id,
                export::OPEN | export::NEXT | export::REVIEW | export::COMMIT | export::CANCEL
            ) && let Err(e) = self.export_action(id, &c.display_name, &m.scope, isolated)
            {
                if self.export.open() {
                    put(
                        unsafe { GetDlgItem(self.hwnd, export::INFO as i32) },
                        &e.to_string(),
                    );
                } else {
                    return Err(e);
                }
            }
            return Ok(());
        }
        if results::ACTIONS.contains(&id) {
            self.result_action(id);
            return Ok(());
        }
        // Standard multiline EDIT expects CRLF. Normalize pasted Unix text
        // within this field without opening the user's clipboard.
        if id & 65535 == INPUT && id >> 16 == EN_CHANGE as usize {
            if self.composing(self.input) {
                return Ok(());
            }
            let raw = read(self.input);
            if raw.contains('\n') && raw.replace("\r\n", "").contains('\n') {
                let formatted = raw.replace("\r\n", "\n").replace('\n', "\r\n");
                put(self.input, &formatted);
                unsafe {
                    SendMessageW(self.input, EM_SETSEL, formatted.encode_utf16().count(), -1);
                }
            }
            if !self.pending {
                self.refresh_tool(m);
                let offer = matches!(m.lookup(&raw), Ok(Some(ref entry)) if entry.state=="已验证");
                if offer != self.reuse {
                    self.reuse = offer;
                    put(
                        unsafe { GetDlgItem(self.hwnd, STUDY as i32) },
                        if offer {
                            "复用已学方法"
                        } else {
                            "学习与反馈"
                        },
                    );
                }
            }
            return Ok(());
        }
        if id == CANCEL {
            if let Some(s) = self.session.as_ref().filter(|_| self.pending) {
                s.cancel();
                put(self.status, "正在中断本轮…");
            }
            return Ok(());
        }
        if self.pending || id >> 16 != 0 {
            return Ok(());
        }
        match id {
            NEW => {
                if self.can_switch() {
                    self.reset(true);
                    self.identify(c)
                }
            }
            USE => {
                let next = read(self.scope).trim().to_owned();
                if next == self.project {
                    return Ok(());
                }
                let key = memory::scope(&c.id, &next)?;
                if !self.can_switch() {
                    put(self.scope, &self.project);
                    return Ok(());
                }
                let db = if isolated {
                    Memory::open(std::path::Path::new(":memory:"), &key)?
                } else {
                    Memory::local(&key)?
                };
                self.tools.clear();
                *m = db;
                self.project = next;
                self.reset(true);
                self.identify(c);
                panel.switch(
                    &c.display_name,
                    if self.project.is_empty() {
                        "个人"
                    } else {
                        &self.project
                    },
                );
            }
            MEMORY => {
                self.check_project()?;
                panel.show(m)?;
            }
            NOTE => {
                self.check_project()?;
                let text = read(self.input);
                m.save("偏好", &text, None)?;
                self.invalidate();
                put(
                    self.status,
                    "已保存至当前记忆范围，输入仍保留。可在「管理记忆」中修改。",
                );
                if !isolated {
                    panel.show(m)?;
                }
            }
            ATTACH => {
                if self.session.is_some() {
                    self.invalidate()
                }
            }
            DRAFT => {
                ensure!(!isolated, "测试窗口不打开外部应用");
                let input = read(self.input);
                if confirm(
                    self.hwnd,
                    "打开 Codex 新草稿",
                    "只把输入框中的文字预填到 Codex 新会话。不会附带记忆或自动发送。继续？",
                ) {
                    links::draft(&input)?;
                    put(self.status, "已请求打开草稿，请在 Codex 确认并手动发送。");
                }
            }
            SEND | RETRY => {
                self.check_project()?;
                ensure!(!isolated || self.simulation, "测试窗口不调用模型");
                let input = read(self.input).trim().to_owned();
                ensure!(
                    !input.is_empty() && input.len() <= INPUT_LIMIT,
                    "请输入 1–4096 个 UTF-8 字节。"
                );
                if !isolated && self.tools.route(&input, &m.scope)? {
                    put(self.input, "");
                    if let Some(q) = self.quick.as_mut() {
                        put(q.input, "");
                    }
                    return Ok(());
                }
                if !isolated && let Some(tool) = crate::browser::Command::parse(&input) {
                    let tool = self.browser.resolve(tool)?;
                    let owner = self
                        .quick
                        .as_ref()
                        .filter(|q| q.open)
                        .map_or(self.hwnd, |q| q.bar);
                    if let Some(prompt) = tool.confirmation()
                        && !confirm(owner, "桌宠工具", &prompt)
                    {
                        return Ok(());
                    }
                    let text = self.browser.run(tool)?;
                    self.local_notice(text);
                    put(self.input, "");
                    if let Some(q) = self.quick.as_mut() {
                        put(q.input, "");
                    }
                    return Ok(());
                }
                ensure!(
                    self.turns < KEEP_TURNS && self.used < 49152,
                    "当前临时会话已到上限，请开始新对话。"
                );
                ensure!(
                    self.tokens + 32 + crate::budget::cost(&input, self.mapped)
                        <= crate::budget::PROMPT,
                    "本轮超出上下文预算，请开启新对话。"
                );
                let with = unsafe { SendMessageW(self.attach, BM_GETCHECK, 0, 0) == 1 };
                let memory = if with {
                    m.bounded(&input, self.tokens + 32, self.mapped)?
                } else {
                    None
                };
                let mut preview = if let Some(ref notes) = memory {
                    format!(
                        "下列参考记忆将一并发给 Codex（{} 个 o200k 词元，{} 字节）\n\n{}",
                        crate::budget::count(notes),
                        notes.len(),
                        notes
                    )
                } else {
                    "本轮不会附带新的记忆。".into()
                };
                if with && !self.mapped {
                    preview.push_str("\n模型编码尚未确认，保守按 UTF-8 字节预算。");
                }
                if self.session.is_some() {
                    preview.push_str("\n将继续当前临时会话。")
                }
                if !cfg!(test)
                    && !self.simulation
                    && !confirm(
                        self.quick
                            .as_ref()
                            .filter(|q| q.open)
                            .map_or(self.hwnd, |q| q.bar),
                        "确认发送到 Codex",
                        &format!(
                            "{}  ·  {}\n发送输入框中的文字？本轮思考强度为{}。\n{preview}",
                            c.display_name,
                            if self.project.is_empty() {
                                "个人".to_string()
                            } else {
                                format!("项目 {}", self.project)
                            },
                            Effort::select(&input).label()
                        ),
                    )
                {
                    return Ok(());
                }
                if self.session.is_none() {
                    self.session = Some(if self.simulation {
                        Session::demo()
                    } else {
                        Session::new(format!("{}。{}", c.display_name, c.tone))?
                    })
                }
                self.metered = 0;
                self.tokens += crate::budget::cost(&input, self.mapped) + 32;
                if let Some(notes) = memory.as_ref() {
                    self.tokens += crate::budget::cost(notes, self.mapped);
                    for item in serde_json::from_str::<Vec<memory::Item>>(notes)? {
                        if item.id > 0 && !self.sources.contains(&item.id) {
                            self.sources.push(item.id);
                        }
                    }
                }
                self.level = Effort::select(&input);
                self.coding = crate::work::coding(&input);
                self.user = input.clone();
                if let Err(e) = self
                    .session
                    .as_ref()
                    .unwrap()
                    .send(Request { input, memory })
                {
                    self.reset(false);
                    self.retry = true;
                    self.controls();
                    return Err(e);
                }
                self.stream = Default::default();
                self.notice.clear();
                self.pending = true;
                self.leave_results();
                if let Some(q) = self.quick.as_mut() {
                    q.set_busy(true);
                }
                self.retry = false;
                self.submitted = false;
                put(self.status, "正在连接本机服务，尚未确认提交。");
                self.controls();
            }
            _ => {}
        }
        Ok(())
    }
    pub fn local_notice(&mut self, text: String) {
        self.result("本机工具", text, false);
    }
    pub fn tick_extension(&mut self, scope: Option<&str>) {
        self.tick_export(scope);
        if let Some(text) = self.tools.tick(scope) {
            let source = self
                .tools
                .source()
                .map_or_else(|| "本地扩展".into(), |id| format!("扩展 /{id}"));
            // A visible result panel or badge already represents this notice.
            // Do not duplicate it later when the conversation is closed.
            if !self.tools.display.active
                && (self.stream_busy()
                    || self.quick_open()
                    || unsafe { IsWindowVisible(self.hwnd) != 0 })
            {
                self.tools.reaction = None;
            }
            let passive = self.tools.display.background;
            self.result(&source, text, passive);
        }
        if let Some((text, passive)) = self.tools.inbox_tick(scope) {
            self.result("后台收件", text, passive);
        }
    }
    pub(crate) fn stream_busy(&self) -> bool {
        self.pending || self.stream.active()
    }
    fn result(&mut self, source: &str, text: String, passive: bool) {
        if text.trim().is_empty() {
            return;
        }
        let show = !passive && !self.stream_busy() && !self.export.open();
        self.results.push(source, text, show, Instant::now());
        if show {
            self.notice.clear();
            self.feedback = Some(Instant::now());
            put(
                self.status,
                "本地结果仅临时保留 10 分钟。点「回对话」可查看原回复。",
            );
        }
        self.refresh_results();
    }
    fn leave_results(&mut self) {
        self.results.leave();
        self.feedback = None;
        self.refresh_results();
    }
    fn result_action(&mut self, id: usize) {
        let now = Instant::now();
        self.results.expire(now);
        if self.results.navigate(id, self.stream_busy()) {
            self.feedback = self.results.selected().map(|_| now);
            if self.results.selected().is_some() {
                put(
                    self.status,
                    "结果保留 10 分钟。Ctrl+R 返回对话，Ctrl+PageUp / PageDown 翻阅。",
                );
            } else if id == results::TOGGLE {
                put(self.status, "已返回对话。Ctrl+R 可以再次查看本地结果。");
            }
            if id == results::CLEAR {
                put(self.status, "已清空当前临时结果。源文件和项目收件箱保留。");
            }
        }
        self.refresh_results();
    }
    fn refresh_results(&mut self) {
        if self.export.open() {
            return;
        }
        self.export_button();
        let nav = self.results.nav(self.stream_busy());
        let selected = nav.position.is_some();
        unsafe {
            for id in results::ACTIONS {
                let btn = GetDlgItem(self.hwnd, id as i32);
                if id == results::TOGGLE {
                    put(btn, &nav.label());
                } else {
                    ShowWindow(btn, if selected { SW_SHOWNOACTIVATE } else { SW_HIDE });
                }
                EnableWindow(btn, nav.enabled(id) as i32);
            }
            ShowWindow(
                self.output,
                if selected { SW_HIDE } else { SW_SHOWNOACTIVATE },
            );
            ShowWindow(
                self.subtitle,
                if selected { SW_HIDE } else { SW_SHOWNOACTIVATE },
            );
            ShowWindow(
                self.result_label,
                if selected { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
            ShowWindow(
                self.result_pane,
                if selected { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
            if let (Some(n), Some(text)) = (nav.position, self.results.selected()) {
                put(self.result_label, &format!("本地结果 {n}/{}", nav.total));
                let body = text.replace('\n', "\r\n");
                if read(self.result_pane) != body {
                    put(self.result_pane, &body);
                    SendMessageW(self.result_pane, EM_SETSEL, 0, 0);
                    SendMessageW(self.result_pane, EM_SCROLLCARET, 0, 0);
                }
            } else {
                put(self.result_pane, "");
                SendMessageW(self.result_pane, EM_EMPTYUNDOBUFFER, 0, 0);
            }
        }
        if let Some(q) = self.quick.as_mut() {
            q.navigation(nav);
            if !q.open || !selected && q.showing_plain() {
                q.forget_body();
            }
        }
    }
    pub(crate) fn defer_tool_result(&mut self, status: String) {
        self.result("本地任务", status, true);
    }
    pub fn result_pose(
        &self,
        now: Instant,
        role: &Character,
        library: &crate::daily::Library,
    ) -> Option<(crate::daily::Action, crate::hya::Pose)> {
        use crate::{daily::Action, roles::ResultGesture};
        let age = now.saturating_duration_since(self.feedback?).as_secs_f32();
        if self.stream_busy()
            || self.results.selected().is_none()
            || (!self.quick_open() && unsafe { IsWindowVisible(self.hwnd) == 0 })
        {
            return None;
        }
        let action = match role.personality.result_gesture {
            ResultGesture::Bright => Action::Pat,
            ResultGesture::Calm => Action::Ponder,
        };
        let clip = library.clip(action);
        (age < clip.duration).then(|| (action, clip.sample(age)))
    }
    pub fn coding(&self) -> bool {
        self.pending && self.coding
    }
    pub fn waiting(&self) -> bool {
        self.pending && self.stream.visible().is_empty()
    }
    pub fn quick_open(&self) -> bool {
        self.quick.as_ref().is_some_and(|q| q.open)
    }
    pub fn open_quick(&mut self, owner: HWND, name: &str) -> Result<()> {
        self.close_draft();
        self.results.expire(Instant::now());
        if self.quick.is_none() {
            self.quick = Some(crate::speech::Speech::new(owner)?);
        }
        self.refresh_results();
        let q = self.quick.as_mut().unwrap();
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
        q.set_busy(self.pending);
        if !q.open {
            q.show(&read(self.input));
        } else {
            unsafe {
                SetForegroundWindow(q.bar);
                SetFocus(q.input);
            }
        }
        self.paint_reply(name);
        Ok(())
    }
    fn paint_reply(&mut self, name: &str) {
        let Some(q) = self.quick.as_mut().filter(|q| q.open) else {
            return;
        };
        if let Some(text) = self.results.selected() {
            let nav = self.results.nav(false);
            q.plain(
                &format!("结果 {}/{}", nav.position.unwrap(), nav.total),
                text,
            );
            return;
        }
        let scope = if self.simulation {
            "离线演示"
        } else if self.project.is_empty() {
            "个人"
        } else {
            &self.project
        };
        let waiting = self.pending && self.stream.visible().is_empty();
        let title = if self.pending || self.stream.active() {
            let status = if waiting {
                match self.level {
                    Effort::Quick => "思考中…",
                    Effort::High => "深入思考中…",
                    Effort::Extra => "极高强度思考中…",
                }
            } else {
                "正在回复"
            };
            format!("{name}    ·    {status}")
        } else {
            format!("{name}    ·    {scope}")
        };
        let streaming = self.pending || self.stream.active();
        let preview = if streaming {
            self.stream.preview()
        } else {
            std::borrow::Cow::Borrowed(self.stream.visible())
        };
        if !self.notice.is_empty() && !streaming {
            q.plain(&title, &self.notice);
            return;
        }
        let body = if waiting {
            "让我想一想…"
        } else if self.stream.visible().is_empty() {
            if self.simulation {
                "这是离线演示。输入任意内容，看看我如何逐字回复吧。"
            } else {
                "我在，今天想聊点什么？"
            }
        } else {
            preview.as_ref()
        };
        q.display(&title, body);
    }
    pub fn route(&mut self, msg: &MSG) -> bool {
        if self.export.open() {
            if msg.message == WM_KEYDOWN
                && msg.wParam == VK_ESCAPE as usize
                && unsafe { IsChild(self.hwnd, msg.hwnd) != 0 }
                && !self.composing(msg.hwnd)
            {
                self.close_draft();
                return true;
            }
            return false;
        }
        if msg.message == WM_KEYDOWN
            && msg.lParam & (1 << 30) == 0
            && unsafe {
                GetKeyState(VK_CONTROL as i32) < 0
                    && GetKeyState(VK_MENU as i32) >= 0
                    && GetKeyState(VK_SHIFT as i32) >= 0
                    && GetPropW(msg.hwnd, w!("Pet.Composition")).is_null()
            }
        {
            let within = |owner| msg.hwnd == owner || unsafe { IsChild(owner, msg.hwnd) != 0 };
            if within(self.hwnd)
                || self
                    .quick
                    .as_ref()
                    .is_some_and(|q| q.open && (within(q.bar) || within(q.bubble)))
            {
                let action = match msg.wParam as u16 {
                    VK_R => Some(results::TOGGLE),
                    VK_PRIOR => Some(results::OLDER),
                    VK_NEXT => Some(results::NEWER),
                    _ => None,
                };
                if let Some(id) = action
                    && self.results.nav(self.stream_busy()).enabled(id)
                {
                    self.result_action(id);
                    return true;
                }
            }
        }
        use crate::speech::{CLOSE, MORE, SUBMIT};
        let Some(q) = self.quick.as_mut().filter(|q| q.open) else {
            return false;
        };
        let h = msg.hwnd;
        if h != q.bar
            && h != q.bubble
            && h != q.input
            && h != q.rich
            && unsafe { IsChild(q.bar, h) == 0 && IsChild(q.bubble, h) == 0 }
        {
            return false;
        }
        let action = if msg.message == crate::panel::COMMAND {
            msg.wParam
        } else if msg.message == WM_KEYDOWN
            && unsafe { GetPropW(q.input, w!("Pet.Composition")).is_null() }
        {
            match msg.wParam as u16 {
                VK_ESCAPE => CLOSE,
                VK_RETURN if h == q.input && unsafe { GetKeyState(VK_SHIFT as i32) >= 0 } => {
                    if self.pending || msg.lParam & (1 << 30) != 0 {
                        return true;
                    }
                    SUBMIT
                }
                _ => return false,
            }
        } else {
            return false;
        };
        match action {
            a if results::ACTIONS.contains(&a) => self.result_action(a),
            a if a == crate::speech::INPUT_CHANGE => q.align_editor(),
            CLOSE | MORE => {
                if !self.pending {
                    put(self.input, &read(q.input));
                }
                q.hide();
                if action == MORE {
                    self.show();
                }
            }
            SUBMIT => {
                if !self.pending {
                    put(self.input, &read(q.input));
                }
                unsafe {
                    PostMessageW(
                        self.hwnd,
                        crate::panel::COMMAND,
                        if self.pending { CANCEL } else { SEND },
                        0,
                    );
                }
            }
            _ => {}
        }
        true
    }
    pub fn poll(&mut self, name: &str, memory: Option<&Memory>) -> bool {
        let was_busy = self.stream_busy();
        let mut done = false;
        if let Some(status) = self.browser.poll() {
            self.defer_tool_result(status);
        }
        if self.pending {
            for _ in 0..256 {
                let Some(s) = &self.session else { break };
                let event = match s.updates.try_recv() {
                    Ok(v) => v,
                    Err(TryRecvError::Empty) => break,
                    Err(_) => Update::Error("本机服务已退出。".into()),
                };
                if self.event(event, name, memory) {
                    done = true;
                    break;
                }
            }
        }
        if self.stream.tick() && self.pending && unsafe { IsWindowVisible(self.hwnd) != 0 } {
            put(
                self.output,
                &format!(
                    "{}我\r\n{}\r\n\r\n{name}\r\n{}",
                    self.history,
                    self.user,
                    self.stream
                        .visible()
                        .replace("\r\n", "\n")
                        .replace('\n', "\r\n")
                ),
            );
            unsafe {
                SendMessageW(self.output, EM_LINESCROLL, 0, 32767);
            }
        }
        if self.results.expire(Instant::now()) || was_busy != self.stream_busy() {
            self.refresh_results();
        }
        if self.quick_open() {
            self.paint_reply(name);
        }
        done
    }
    fn event(&mut self, event: Update, name: &str, memory: Option<&Memory>) -> bool {
        match event {
            Update::Snapshot(s) => {
                self.stream.finish(&s);
                return false;
            }
            Update::Delta(chunk) => {
                self.stream.push(&chunk);
                return false;
            }
            Update::Meter { used, known } => {
                self.mapped = known;
                self.metered = used;
                return false;
            }
            Update::Submitted => {
                self.submitted = true;
                put(self.status, "已提交到 Codex，正在等待回复…");
                return false;
            }
            Update::Answer(text) => {
                self.turns += 1;
                self.used += self.user.len() + text.len();
                let exchange = format!(
                    "我\r\n{}\r\n\r\n{name}\r\n{}\r\n\r\n",
                    self.user,
                    text.replace("\r\n", "\n").replace('\n', "\r\n")
                );
                self.history.push_str(&exchange);
                put(self.output, &self.history);
                unsafe {
                    SendMessageW(self.output, EM_SETSEL, usize::MAX, -1);
                    SendMessageW(self.output, EM_LINESCROLL, 0, 32767);
                }
                put(self.input, "");
                self.tokens = if self.metered > 0 {
                    self.metered
                } else {
                    self.tokens + crate::budget::cost(&text, self.mapped)
                };
                self.stream.finish(&text);
                if let Some(q) = self.quick.as_mut() {
                    put(q.input, "");
                    q.set_busy(false);
                }
                self.export.answer_scope = memory.map(|m| m.scope.clone());
                self.last_answer = text;
                if let Some(m) = memory {
                    let _ = m.chat_event(&self.user);
                }
                put(
                    self.status,
                    &format!(
                        "已收到回复    ·    第 {} / {KEEP_TURNS} 轮    ·    可继续追问",
                        self.turns
                    ),
                );
            }
            other => {
                let message = match other {
                    Update::Error(e) => e,
                    _ => if self.submitted {
                        "本轮已中断。"
                    } else {
                        "已取消等待。 "
                    }
                    .to_owned(),
                };
                let results = std::mem::take(&mut self.results);
                self.reset(false);
                self.results = results;
                self.refresh_results();
                self.retry = true;
                self.notice = format!("{message} 输入已保留，可以重新发送。");
                put(
                    self.status,
                    &format!("{message} 输入已保留，重试会开始新会话。"),
                );
            }
        }
        self.pending = false;
        self.controls();
        true
    }
    pub fn verify_scale(&mut self, atlas: &Atlas) -> Result<()> {
        put(self.input, "输入法\r\n测试");
        unsafe {
            let base = GetDpiForWindow(self.hwnd);
            let mut initial = RECT::default();
            GetClientRect(self.hwnd, &mut initial);
            for dpi in [120, 144, 192, 96, 144, 120, base] {
                let mut old = RECT::default();
                GetWindowRect(self.hwnd, &mut old);
                SendMessageW(
                    self.hwnd,
                    WM_DPICHANGED,
                    dpi as usize * 65537,
                    (&old as *const RECT) as isize,
                );
                let mut msg = MSG::default();
                ensure!(
                    PeekMessageW(
                        &mut msg,
                        self.hwnd,
                        crate::scale::RESCALE,
                        crate::scale::RESCALE,
                        PM_REMOVE
                    ) != 0
                );
                self.resize(msg.wParam as u32, atlas);
                let mut r = RECT::default();
                GetClientRect(self.hwnd, &mut r);
                for h in [
                    self.input,
                    self.output,
                    self.result_pane,
                    self.result_label,
                    GetDlgItem(self.hwnd, results::TOGGLE as i32),
                    GetDlgItem(self.hwnd, results::NEWER as i32),
                    self.attach,
                    self.status,
                    GetDlgItem(self.hwnd, SEND as i32),
                    GetDlgItem(self.hwnd, STUDY as i32),
                    GetDlgItem(self.hwnd, export::BODY as i32),
                    GetDlgItem(self.hwnd, export::COMMIT as i32),
                ] {
                    let mut child = RECT::default();
                    GetWindowRect(h, &mut child);
                    MapWindowPoints(null_mut(), self.hwnd, (&mut child as *mut RECT).cast(), 2);
                    // Simulated DPI messages do not change OS nonclient metrics.
                    ensure!(
                        child.left >= 0
                            && child.top >= 0
                            && child.right <= r.right
                            && child.bottom <= r.bottom,
                        "DPI {dpi} overflow"
                    );
                }
                ensure!(read(self.input) == "输入法\r\n测试");
                if dpi == base {
                    ensure!(r.right == initial.right && r.bottom == initial.bottom);
                }
            }
        }
        println!("chat_dpi=96/120/144/192 roundtrip=ok");
        Ok(())
    }
    pub fn verify(&mut self, c: &Character, m: &mut Memory, panel: &mut Panel) -> Result<()> {
        unsafe {
            SendMessageW(self.input, WM_IME_STARTCOMPOSITION, 0, 0);
            ensure!(self.composing(self.input));
            SendMessageW(self.input, WM_IME_ENDCOMPOSITION, 0, 0);
            ensure!(!self.composing(self.input));
        }
        put(self.input, "今天喝什么？\nRust + 中文");
        self.action(INPUT | ((EN_CHANGE as usize) << 16), c, m, panel, true)?;
        println!("native_ime_composition=ok pasted_lf=normalized");
        ensure!(read(self.input) == "今天喝什么？\r\nRust + 中文");
        self.action(NOTE, c, m, panel, true)?;
        unsafe {
            ShowWindow(panel.hwnd, SW_HIDE);
        }
        ensure!(m.context("今天喝什么")?.is_some());
        m.clear()?;
        self.reset(true);
        ensure!(m.context("今天喝什么")?.is_none() && read(self.input).is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_keyboard_cancel_and_long_document() -> Result<()> {
        let mut panel = Panel::new()?;
        let c = crate::roles::Pack::character("whale")?;
        let mut m = Memory::open(std::path::Path::new(":memory:"), "whale/qa")?;
        let mut chat = Chat::new()?;
        let mut q = crate::speech::Speech::new(panel.hwnd)?;
        q.open = true;
        let field = q.input;
        let long = format!("{}末尾", "段落内容 **加粗**\n\n".repeat(180));
        q.display("测试", &long);
        ensure!(read(q.rich).contains("末尾"));
        let mut rc = RECT::default();
        unsafe {
            GetWindowRect(q.bubble, &mut rc);
        }
        ensure!(rc.bottom - rc.top <= 310 * unsafe { GetDpiForWindow(panel.hwnd) } as i32 / 96);
        chat.quick = Some(q);
        chat.simulation = true;
        let key = MSG {
            hwnd: field,
            message: WM_KEYDOWN,
            wParam: VK_RETURN as usize,
            ..Default::default()
        };
        put(field, "取消时保留草稿");
        unsafe {
            SendMessageW(field, WM_IME_STARTCOMPOSITION, 0, 0);
            ensure!(!chat.route(&key));
            SendMessageW(field, WM_IME_ENDCOMPOSITION, 0, 0);
        }
        ensure!(chat.route(&key));
        let mut cmd = MSG::default();
        let mut found = false;
        unsafe {
            while PeekMessageW(
                &mut cmd,
                chat.hwnd,
                crate::panel::COMMAND,
                crate::panel::COMMAND,
                PM_REMOVE,
            ) != 0
            {
                if cmd.wParam == SEND {
                    found = true;
                    break;
                }
            }
        }
        ensure!(found);
        chat.action(SEND, &c, &mut m, &mut panel, true)?;
        ensure!(chat.waiting());
        chat.action(CANCEL, &c, &mut m, &mut panel, true)?;
        let start = std::time::Instant::now();
        while chat.pending {
            ensure!(start.elapsed().as_secs() < 3);
            chat.poll(&c.display_name, Some(&m));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ensure!(
            chat.retry
                && read(field) == "取消时保留草稿"
                && !chat.waiting()
                && chat.session.is_none()
        );
        Ok(())
    }
    #[test]
    fn project_switch_discards_literal_views_and_cached_text() -> Result<()> {
        let mut panel = Panel::new()?;
        let role = crate::roles::Pack::character("whale")?;
        let mut memory = Memory::open(std::path::Path::new(":memory:"), "whale")?;
        let mut chat = Chat::new()?;
        let mut bubble = crate::speech::Speech::new(panel.hwnd)?;
        bubble.open = true;
        let rich = bubble.rich;
        chat.quick = Some(bubble);
        chat.local_notice("**private**\n/tools 只读".into());
        chat.poll("小鲸", None);
        assert!(read(rich).contains("**private**"));
        chat.defer_tool_result("只在前一个项目中".into());
        chat.poll("小鲸", None);
        assert_eq!(chat.results.nav(false).unread, 1);
        assert!(!read(rich).contains("前一个项目"));
        put(chat.scope, "项目二");
        chat.action(USE, &role, &mut memory, &mut panel, true)?;
        assert_eq!(memory.scope, "whale/项目二");
        assert!(read(rich).is_empty() && read(chat.result_pane).is_empty());
        assert!(chat.results.selected().is_none() && chat.results.nav(false).total == 0);
        chat.poll("小鲸", None);
        assert!(!read(rich).contains("private"));
        assert!(chat.feedback.is_none());
        Ok(())
    }

    #[test]
    fn cancelled_stream_retains_unread_results_but_never_adds_them_to_the_draft() -> Result<()> {
        let parent = Panel::new()?;
        let mut chat = Chat::new()?;
        let mut bubble = crate::speech::Speech::new(parent.hwnd)?;
        bubble.open = true;
        let input = bubble.input;
        let rich = bubble.rich;
        chat.quick = Some(bubble);
        put(input, "继续上次的讨论");
        chat.pending = true;
        chat.local_notice("**私密草案**".into());
        chat.result_action(results::TOGGLE);
        assert!(chat.results.selected().is_none());
        chat.event(Update::Error("合成测试".into()), "小鲸", None);
        chat.poll("小鲸", None);
        assert!(read(rich).contains("合成测试") && !read(rich).contains("私密"));
        chat.result_action(results::TOGGLE);
        chat.poll("小鲸", None);
        assert!(read(rich).contains("**私密草案**"));
        assert_eq!(read(input), "继续上次的讨论");
        assert!(chat.history.is_empty() && chat.sources.is_empty() && chat.last_answer.is_empty());
        assert!(
            chat.results
                .expire(Instant::now() + std::time::Duration::from_secs(601))
        );
        chat.refresh_results();
        assert!(read(rich).is_empty() && read(chat.result_pane).is_empty());
        chat.poll("小鲸", None);
        assert!(read(rich).contains("合成测试"));
        Ok(())
    }

    #[test]
    fn same_text_can_switch_between_markdown_and_literal() -> Result<()> {
        let panel = Panel::new()?;
        let mut bubble = crate::speech::Speech::new(panel.hwnd)?;
        bubble.open = true;
        let sample = "**测试** [文字](https://example.invalid/)";
        bubble.display("聊天", sample);
        assert!(!read(bubble.rich).contains("**"));
        bubble.plain("来信", sample);
        assert_eq!(read(bubble.rich), sample);
        bubble.display("聊天", sample);
        assert!(!read(bubble.rich).contains("**"));
        Ok(())
    }

    #[test]
    fn tool_completion_does_not_replace_or_enter_stream() -> Result<()> {
        let _parent = Panel::new()?;
        let mut chat = Chat::new()?;
        chat.pending = true;
        chat.defer_tool_result("策略已安装".into());
        chat.poll("小鲸", None);
        assert!(chat.notice.is_empty());
        chat.event(Update::Answer("桌宠的回复".into()), "小鲸", None);
        while chat.stream.tick() {}
        chat.poll("小鲸", None);
        assert!(chat.notice.is_empty() && chat.stream.visible() == "桌宠的回复");
        assert!(!chat.history.contains("策略已安装") && chat.results.nav(false).unread == 1);
        chat.result_action(results::TOGGLE);
        assert!(read(chat.result_pane).contains("策略已安装"));
        chat.invalidate();
        assert!(read(chat.result_pane).is_empty() && chat.results.nav(false).total == 0);
        Ok(())
    }
    #[test]
    #[ignore = "one synthetic live Codex turn, no memory or project data"]
    fn speech_live_once() -> Result<()> {
        live_turn(false)
    }
    #[test]
    #[ignore = "one synthetic live coding request without memory or project data"]
    fn coding_live_once() -> Result<()> {
        live_turn(true)
    }
    fn live_turn(coding: bool) -> Result<()> {
        let panel = Panel::new()?;
        let mut chat = Chat::new()?;
        let mut q = crate::speech::Speech::new(panel.hwnd)?;
        q.open = true; // Keep the parent hidden while exercising the real RichEdit control.
        chat.quick = Some(q);
        let prompt=if coding {"请写一个 Rust 函数 fn twice(n: i32) -> i32，返回 n 的两倍。只用 Markdown 代码块回复，禁止调用工具或读写文件。"} else {"请只用 Markdown 回复一行二级标题“午后计划”和三条各十个字左右的中文休息建议，其中加粗“喝水”。"}.to_string();
        chat.coding = crate::work::coding(&prompt);
        ensure!(Effort::select(&prompt) == Effort::Quick);
        let session = Session::new("小鲸。".into())?;
        let start = std::time::Instant::now();
        session.send(Request {
            input: prompt,
            memory: None,
        })?;
        chat.pending = true;
        let mut chunks = 0;
        let mut first = None;
        let mut first_visible = None;
        let end = loop {
            ensure!(chat.coding() == coding);
            let event = session
                .updates
                .recv_timeout(std::time::Duration::from_secs(150))?;
            match &event {
                Update::Delta(s) if !s.is_empty() => {
                    chunks += 1;
                    first.get_or_insert(start.elapsed());
                }
                Update::Error(e) => anyhow::bail!("{e}"),
                Update::Cancelled => anyhow::bail!("unexpected cancellation"),
                _ => {}
            }
            let done = chat.event(event, "小鲸", None);
            if chat.stream.tick() {
                chat.paint_reply("小鲸");
                if !read(chat.quick.as_ref().unwrap().rich).trim().is_empty() {
                    first_visible.get_or_insert(start.elapsed());
                }
            }
            if done {
                break start.elapsed();
            }
        };
        while chat.stream.tick() {
            chat.paint_reply("小鲸");
        }
        chat.paint_reply("小鲸");
        let visible = read(chat.quick.as_ref().unwrap().rich);
        println!(
            "low chunks={chunks} first_delta={first:?} first_visible={first_visible:?} complete={end:?} chars={}",
            visible.chars().count()
        );
        ensure!(
            chunks > 0
                && first_visible.is_some_and(|t| t < end)
                && !chat.coding()
                && (if coding {
                    visible.contains("fn twice") && visible.contains("i32")
                } else {
                    visible.contains("喝水")
                })
                && !visible.contains("**")
                && !visible.contains("##"),
            "live Markdown or delta check failed"
        );
        Ok(())
    }
    #[test]
    #[ignore = "one synthetic retry via local signed-in Codex"]
    fn retry_live() -> Result<()> {
        let mut panel = Panel::new()?;
        let mut m = Memory::open(std::path::Path::new(":memory:"), "whale/qa")?;
        let mut chat = Chat::new()?;
        let c = crate::roles::Pack::character("whale")?;
        let q = "只回复 PETOK";
        put(chat.input, q);
        chat.session = Some(Session::disconnect_fixture());
        let click = |chat: &mut Chat, panel: &mut Panel, m: &mut Memory, id: usize| -> Result<()> {
            unsafe {
                let btn = GetDlgItem(chat.hwnd, id as i32);
                ensure!(IsWindowEnabled(btn) != 0);
                SendMessageW(btn, BM_CLICK, 0, 0);
                let mut msg = MSG::default();
                while PeekMessageW(
                    &mut msg,
                    chat.hwnd,
                    crate::panel::COMMAND,
                    crate::panel::COMMAND,
                    PM_REMOVE,
                ) != 0
                {
                    if msg.wParam == id {
                        return chat.action(id, &c, m, panel, false);
                    }
                }
            }
            anyhow::bail!("button failed")
        };
        for id in [SEND, RETRY] {
            click(&mut chat, &mut panel, &mut m, id)?;
            let start = std::time::Instant::now();
            while chat.pending {
                ensure!(start.elapsed().as_secs() < 145);
                std::thread::sleep(std::time::Duration::from_millis(25));
                chat.poll(&c.display_name, Some(&m));
            }
            if id == SEND {
                ensure!(chat.retry && read(chat.input) == q && chat.session.is_none());
                println!("PASS channel disconnect, draft retained");
            } else {
                ensure!(
                    read(chat.output).contains("PETOK")
                        && chat.turns == 1
                        && !chat.retry
                        && read(chat.input).is_empty(),
                    "retry did not return expected answer: {}",
                    read(chat.status)
                );
                println!("PASS native Retry button -> new live turn -> fresh reply");
            }
        }
        Ok(())
    }
}

use super::{
    Build,
    engine::{self, LABELS},
    report,
    store::{self, Review},
};
use crate::{
    chat::confirm,
    memory::Memory,
    panel::{put, wide},
    scale::Layout,
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{Dialogs::*, EM_SETLIMITTEXT},
            HiDpi::*,
            Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const BUILD: usize = 601;
const ACCEPT: usize = 602;
const STOP: usize = 603;
const SAMPLE: usize = 604;
const RUN: usize = 605;
const SAVE: usize = 606;
const ROLLBACK: usize = 607;
const DISABLE: usize = 608;
const HISTORY: usize = 609;
const CODE: usize = 610;
const PLAN: usize = 611;
const OUTPUT: usize = 612;
const ORDER: usize = 613;

fn picker(owner: HWND, save: bool) -> Result<Vec<PathBuf>> {
    let mut buffer = vec![0u16; 65536];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: if save {
            w!("文本清单\0*.txt\0")
        } else {
            w!("PNG 截图\0*.png\0")
        },
        lpstrTitle: if save {
            w!("新建清单 · 不能覆盖已有文件")
        } else {
            w!("选择本次使用的 PNG 截图 · 最多 128 张")
        },
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrDefExt: if save { w!("txt") } else { null() },
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | OFN_DONTADDTORECENT
            | OFN_NODEREFERENCELINKS
            | if save {
                OFN_NOTESTFILECREATE
            } else {
                OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT
            },
        ..Default::default()
    };
    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if ok == 0 {
        ensure!(
            unsafe { CommDlgExtendedError() } == 0,
            "文件选择失败，请减少数量"
        );
        return Ok(vec![]);
    }
    let mut parts = buffer
        .split(|c| *c == 0)
        .take_while(|p| !p.is_empty())
        .map(|p| PathBuf::from(OsString::from_wide(p)));
    let first = parts.next().context("请选择文件")?;
    let mut files = Vec::new();
    for part in parts {
        ensure!(
            !save && part.file_name() == Some(part.as_os_str()) && files.len() < 128,
            "只支持同一文件夹内的 128 张 PNG"
        );
        files.push(first.join(part));
    }
    if files.is_empty() {
        files.push(first);
    }
    Ok(files)
}

pub struct Workshop {
    pub hwnd: HWND,
    pub layout: Layout,
    header: HWND,
    status: HWND,
    view: HWND,
    order: HWND,
    scope: String,
    question: String,
    build: Option<Build>,
    review: Option<Review>,
    report: Option<String>,
}
impl Drop for Workshop {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
impl Workshop {
    pub fn new() -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let dpi = GetDpiForSystem();
            let s = |x: i32| x * dpi as i32 / 96;
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut rect = RECT {
                right: s(628),
                bottom: s(568),
                ..Default::default()
            };
            AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi);
            let hwnd = CreateWindowExW(
                0,
                w!("Haiyue.Pet.Memory"),
                w!("海月 · 工具工坊"),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            ensure!(!hwnd.is_null(), "创建工具工坊失败");
            let add = |class, text, flags: u32, id: usize, x, y, width, height| -> Result<HWND> {
                let h = CreateWindowExW(
                    0,
                    class,
                    text,
                    flags | WS_VISIBLE | WS_CHILD,
                    s(x),
                    s(y),
                    s(width),
                    s(height),
                    hwnd,
                    id as HMENU,
                    instance,
                    null(),
                );
                ensure!(!h.is_null(), "创建工坊控件失败");
                Ok(h)
            };
            let header = add(w!("STATIC"), w!("截图归档清单"), 0, 0, 20, 14, 588, 34)?;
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
            SendMessageW(header, WM_SETFONT, font as usize, 0);
            add(w!("STATIC"), w!("分组顺序"), 0, 0, 20, 61, 78, 26)?;
            let order = add(
                w!("COMBOBOX"),
                w!(""),
                WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
                ORDER,
                100,
                55,
                200,
                186,
            )?;
            for label in LABELS {
                SendMessageW(order, CB_ADDSTRING, 0, wide(label).as_ptr() as isize);
            }
            for (id, text, x, y, width) in [
                (BUILD, w!("生成并测试"), 310, 53, 116),
                (STOP, w!("取消 / 丢弃候选"), 436, 53, 172),
                (ACCEPT, w!("审核安装…"), 20, 105, 128),
                (PLAN, w!("验收预览"), 158, 105, 104),
                (CODE, w!("查看源码"), 272, 105, 104),
                (SAMPLE, w!("试跑样例"), 386, 105, 106),
                (HISTORY, w!("审批记录"), 502, 105, 106),
                (RUN, w!("选择 PNG 并运行…"), 20, 448, 193),
                (SAVE, w!("新建清单…"), 223, 448, 124),
                (ROLLBACK, w!("回滚上一版"), 357, 448, 129),
                (DISABLE, w!("停用并移除"), 496, 448, 112),
            ] {
                add(w!("BUTTON"), text, WS_TABSTOP, id, x, y, width, 35)?;
            }
            let view = add(
                w!("EDIT"),
                w!(""),
                WS_TABSTOP
                    | WS_BORDER
                    | WS_VSCROLL
                    | (ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32,
                OUTPUT,
                20,
                154,
                588,
                278,
            )?;
            SendMessageW(view, EM_SETLIMITTEXT, 100000, 0);
            let status = add(w!("STATIC"), w!(""), 0, 0, 20, 501, 588, 57)?;
            let mut layout = Layout::capture(hwnd, dpi);
            layout.resize(dpi);
            DeleteObject(font);
            Ok(Self {
                hwnd,
                layout,
                header,
                status,
                view,
                order,
                scope: String::new(),
                question: String::new(),
                build: None,
                review: None,
                report: None,
            })
        }
    }
    fn mode(&self) -> u8 {
        unsafe { SendMessageW(self.order, CB_GETCURSEL, 0, 0) as u8 }
    }
    fn refresh(&self, m: &Memory) -> Result<()> {
        let running = self.build.is_some();
        let pending = self.review.is_some();
        let free = !running && !pending;
        let installed = store::active(m);
        let broken = installed.is_err();
        let active = installed.as_ref().is_ok_and(|x| x.is_some());
        let selected = installed
            .as_ref()
            .ok()
            .and_then(|t| t.as_ref())
            .is_some_and(|v| v.bundle.goal() == self.mode());
        let prior = store::prior(m).is_ok_and(|v| v.is_some());
        let has_output = self.report.is_some();
        for (id, on) in [
            (ORDER, free && self.question.is_empty()),
            (BUILD, free && !broken),
            (STOP, !free),
            (PLAN, pending),
            (ACCEPT, pending),
            (CODE, pending || free && active),
            (SAMPLE, free && selected),
            (RUN, free && selected),
            (SAVE, free && has_output),
            (HISTORY, free),
            (ROLLBACK, free && prior),
            (DISABLE, free && (active || broken)),
        ] {
            unsafe {
                EnableWindow(GetDlgItem(self.hwnd, id as i32), on as i32);
            }
        }
        let text = match installed? {
            Some(tool) => tool.label(),
            None => "尚未安装  ·  先选分组顺序，再生成和测试".into(),
        };
        put(
            self.status,
            &format!("当前工具    {text}\r\n仅本角色和项目可用。每次读取图片均需重新确认。"),
        );
        Ok(())
    }
    fn welcome(&self, m: &Memory) -> Result<()> {
        self.refresh(m)?;
        let text = if let Some(tool) = store::active(m)? {
            format!(
                "{}\r\n\r\n{}\r\n\r\n选中已安装的顺序即可试跑或选择 PNG。切换到其他顺序后，需生成候选并批准安装。\r\n\r\nSHA-256  {}",
                tool.label(),
                tool.bundle.draft.notes,
                tool.digest
            )
        } else {
            "把截图按文件名日期、宽高分组，生成一张只读清单。\r\n\r\n01    选择顺序，离线生成 WASM 代码。\r\n02    查看独立验收结果与权限，决定是否安装。\r\n03    试跑样例，或选择本机 PNG。\r\n\r\n日期识别支持 2026-12-26、20261226 等格式。无日期或结构异常的文件会单独标明。原图不移动、不修改。".into()
        };
        put(self.view, &text);
        Ok(())
    }
    pub fn show(&mut self, m: &Memory, q: &str) -> Result<()> {
        let requested = if q.trim().is_empty() {
            None
        } else {
            Some(
                engine::goal(q)
                    .context("工具工坊当前支持截图归档清单。其他需求仍可保留在学习队列中。")?,
            )
        };
        ensure!(
            self.build.is_none() && self.review.is_none(),
            "请先完成或取消工坊中的上一个任务"
        );
        self.scope = m.scope.clone();
        self.report = None;
        self.question = q.trim().to_owned();
        let mode = requested
            .or_else(|| store::active(m).ok().flatten().map(|v| v.bundle.goal()))
            .unwrap_or(0);
        put(self.header, &format!("截图归档清单    /    {}", self.scope));
        unsafe {
            SendMessageW(self.order, CB_SETCURSEL, mode as usize, 0);
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
        if let Err(e) = self.welcome(m) {
            put(
                self.view,
                &format!("当前插件已禁止运行。请回滚或移除。\r\n{e}"),
            );
        }
        Ok(())
    }
    fn cancel(&mut self, m: &Memory) {
        if let Some(job) = self.build.take() {
            let _ = job.stop(m);
        }
        if let Some(r) = self.review.take() {
            let _ = r.request.cancel(m);
        }
        self.report = None;
        put(self.view, "");
    }
    pub fn close(&mut self, m: &Memory) {
        self.cancel(m);
        self.scope.clear();
        self.question.clear();
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }
    pub fn tick(&mut self, m: &Memory) {
        if self.scope.is_empty() {
            return;
        }
        if self.scope != m.scope || unsafe { IsWindowVisible(self.hwnd) } == 0 {
            self.close(m);
            return;
        }
        if let Some(job) = &mut self.build {
            match job.poll(m) {
                Ok(None) => {}
                Ok(Some(r)) => {
                    self.build = None;
                    put(self.view, &r.preview);
                    self.review = Some(r);
                    let _ = self.refresh(m);
                }
                Err(e) => {
                    self.cancel(m);
                    let _ = self.refresh(m);
                    put(self.view, &format!("未安装候选。{e}"));
                }
            }
        } else if self
            .review
            .as_ref()
            .is_some_and(|r| !r.request.live(m).unwrap_or(false))
        {
            self.cancel(m);
            let _ = self.refresh(m);
            put(self.view, "需求已移除，候选已丢弃。");
        }
    }
    pub fn handle(&mut self, m: &mut Memory, id: usize, child: HWND) -> bool {
        if self.scope == m.scope
            && id == (ORDER | ((CBN_SELCHANGE as usize) << 16))
            && child == self.order
        {
            self.report = None;
            let _ = self.welcome(m);
            return false;
        }
        if self.scope != m.scope
            || !(BUILD..=CODE).contains(&id) && id != PLAN
            || child.is_null()
            || unsafe {
                GetDlgItem(self.hwnd, id as i32) != child
                    || IsWindowEnabled(child) == 0
                    || IsWindowVisible(self.hwnd) == 0
            }
        {
            return false;
        }
        let result = self.action(m, id);
        let _ = self.refresh(m);
        result.unwrap_or_else(|e| {
            put(self.view, &e.to_string());
            false
        })
    }
    fn action(&mut self, m: &mut Memory, id: usize) -> Result<bool> {
        let h = self.hwnd;
        match id {
            BUILD => {
                let mode = self.mode();
                let label = LABELS.get(mode as usize).context("请先选择分组顺序")?;
                if store::active(m)?.is_some_and(|v| v.bundle.goal() == mode) {
                    put(
                        self.view,
                        "已安装相同规则，可直接试跑或选择图片，无需重新编译。",
                    );
                    return Ok(false);
                }
                ensure!(
                    self.question.is_empty() || engine::goal(&self.question) == Some(mode),
                    "所选顺序和学习请求不一致，请从右键菜单创建新的独立需求。"
                );
                if !confirm(
                    h,
                    "在本机开发工具",
                    &format!(
                        "{}  ·  {}\n\n离线样例合成，费用上限 0，不联网。只传递分组规则编号，使用合成数据。一次构建，限时 8 秒，无自动重试。\n\n生成代码、清单、测试和说明，完成后仍需审核。继续吗？",
                        m.scope, label
                    ),
                ) {
                    return Ok(false);
                }
                let q = if self.question.is_empty() {
                    [
                        engine::ID,
                        "screenshot.month",
                        "screenshot.size",
                        "screenshot.size-month",
                    ][mode as usize]
                } else {
                    &self.question
                };
                let job = Build::start(m, q)?;
                self.build = Some(job);
                put(
                    self.view,
                    "正在隔离工作区合成代码、编译并执行样例和独立验收…",
                );
            }
            STOP => {
                self.cancel(m);
                self.question.clear();
                if let Some(previous) = store::active(m)? {
                    unsafe {
                        SendMessageW(self.order, CB_SETCURSEL, previous.bundle.goal() as usize, 0);
                    }
                }
                put(self.view, "已停止，未改变当前工具。");
            }
            PLAN => put(
                self.view,
                &self.review.as_ref().context("没有候选")?.preview,
            ),
            ACCEPT => {
                let r = self.review.as_ref().context("没有候选")?;
                let yes = confirm(
                    h,
                    "批准本项目安装？",
                    &format!(
                        "角色与项目  {}\n{}\n\n只安装本次审核的版本。选择否会丢弃候选。",
                        m.scope, r.preview
                    ),
                );
                self.review.take().unwrap().decide(m, yes)?;
                if yes {
                    self.report = None;
                }
                self.question.clear();
                if !yes && let Some(previous) = store::active(m)? {
                    unsafe {
                        SendMessageW(self.order, CB_SETCURSEL, previous.bundle.goal() as usize, 0);
                    }
                }
                put(
                    self.view,
                    if yes {
                        "已安装。可以试跑样例，或选择 PNG 生成清单。"
                    } else {
                        "已拒绝安装，当前工具保持不变。"
                    },
                );
                return Ok(yes);
            }
            CODE => {
                let bundle = if let Some(r) = &self.review {
                    r.package.clone()
                } else {
                    store::active(m)?.context("没有工具")?.bundle
                };
                put(
                    self.view,
                    &format!(
                        "{}\n\n{}",
                        serde_json::to_string_pretty(&bundle.draft)?,
                        bundle.draft.source
                    )
                    .replace('\n', "\r\n"),
                );
            }
            SAMPLE | RUN => {
                let item = store::active(m)?.context("工具尚未安装")?;
                ensure!(item.bundle.goal() == self.mode(), "请先安装所选规则");
                let mut plugin = item.bundle.load(item.bundle.goal())?;
                if id == SAMPLE {
                    put(self.view, &report::sample(&mut plugin)?);
                } else {
                    let paths = picker(h, false)?;
                    if paths.is_empty() {
                        return Ok(false);
                    }
                    let yes = confirm(
                        h,
                        "仅本次读取 PNG 元数据",
                        &format!(
                            "{} · {}\n已选择 {} 张。\n\n按文件名提取日期，只读取 PNG 头和块结构，跳过图像数据。插件只获得日期和宽高。文件名显示在清单内，不会上传。继续吗？",
                            m.scope,
                            item.label(),
                            paths.len()
                        ),
                    );
                    let text = report::files(&mut plugin, &paths, yes)?;
                    put(self.view, &text);
                    self.report = Some(text);
                }
            }
            SAVE => {
                let text = self.report.as_deref().context("先选择 PNG")?;
                if let Some(path) = picker(h, true)?.first() {
                    report::export(path, text)?;
                    put(
                        self.view,
                        &format!("已新建清单，原图未改变。\r\n\r\n{text}"),
                    );
                }
            }
            ROLLBACK | DISABLE => {
                let prompt = if id == ROLLBACK {
                    format!(
                        "恢复 {}，移除当前版本？",
                        store::prior(m)?.context("没有上一版")?.label()
                    )
                } else {
                    "停用并删除本范围中的当前和上一版工具？已导出的清单保留。".into()
                };
                if confirm(h, "管理归档工具", &prompt) {
                    store::remove(m, id == ROLLBACK)?;
                    self.report = None;
                    self.question.clear();
                    let goal = store::active(m)?.map_or(0, |v| v.bundle.goal());
                    unsafe {
                        SendMessageW(self.order, CB_SETCURSEL, goal as usize, 0);
                    }
                    self.welcome(m)?;
                    return Ok(true);
                }
            }
            HISTORY => put(self.view, &store::history(m)?),
            _ => {}
        }
        Ok(false)
    }
}

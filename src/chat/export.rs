//! Local review is independent of a live extension session. Only the final
//! button starts a one-request writer, so games and project listeners stay up.
use super::*;
use crate::extensions::export::{Job, Writer};
use std::time::Duration;

pub(super) const OPEN: usize = 460;
const FIRST: usize = 461;
const FORMAT: usize = 462;
pub(super) const NEXT: usize = 463;
const HELP: usize = 464;
pub(super) const TITLE: usize = 466;
pub(super) const BODY: usize = 468;
pub(super) const INFO: usize = 469;
pub(super) const CANCEL: usize = 470;
pub(super) const REVIEW: usize = 471;
pub(super) const COMMIT: usize = 472;
const LIFETIME: Duration = Duration::from_secs(300);

pub(super) fn add_controls(
    add: impl Fn(*const u16, *const u16, u32, usize, i32, i32, i32, i32) -> Result<HWND>,
) -> Result<()> {
    let make = |class, text, style, id, x, y, width, height| -> Result<HWND> {
        let h = add(class, text, style, id, x, y, width, height)?;
        unsafe {
            ShowWindow(h, SW_HIDE);
        }
        Ok(h)
    };
    make(w!("STATIC"), w!("另存本轮回复"), 0, FIRST, 20, 17, 160, 26)?;
    make(w!("STATIC"), w!(""), 0x80, FORMAT, 180, 17, 406, 26)?;
    make(
        w!("BUTTON"),
        w!("切换格式"),
        WS_TABSTOP,
        NEXT,
        20,
        50,
        112,
        34,
    )?;
    make(w!("STATIC"), w!(""), 0x80, HELP, 146, 53, 440, 45)?;
    make(w!("STATIC"), w!("标题"), 0, 465, 20, 106, 62, 26)?;
    let edit = WS_TABSTOP | WS_BORDER;
    let title = make(
        w!("EDIT"),
        w!(""),
        edit | ES_AUTOHSCROLL as u32,
        TITLE,
        83,
        102,
        503,
        31,
    )?;
    make(
        w!("STATIC"),
        w!("正文    可编辑或删去不需要的内容。导出不会发送给模型。"),
        0,
        467,
        20,
        151,
        566,
        26,
    )?;
    let body = make(
        w!("EDIT"),
        w!(""),
        edit | WS_VSCROLL | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32,
        BODY,
        20,
        181,
        566,
        259,
    )?;
    make(w!("STATIC"), w!(""), 0x80, INFO, 20, 451, 566, 75)?;
    make(
        w!("BUTTON"),
        w!("取消"),
        WS_TABSTOP,
        CANCEL,
        20,
        537,
        104,
        36,
    )?;
    make(
        w!("BUTTON"),
        w!("核对草稿"),
        WS_TABSTOP,
        REVIEW,
        299,
        537,
        131,
        36,
    )?;
    make(
        w!("BUTTON"),
        w!("确认生成"),
        WS_TABSTOP,
        COMMIT,
        445,
        537,
        141,
        36,
    )?;
    unsafe {
        for (h, limit) in [(title, 128), (body, 65536)] {
            SendMessageW(h, EM_SETLIMITTEXT, limit, 0);
            ensure!(windows_sys::Win32::UI::Shell::SetWindowSubclass(h, Some(ime_edit), 1, 0) != 0);
        }
    }
    Ok(())
}
struct Draft {
    restore: Vec<HWND>,
    started: Instant,
    scope: String,
    turn: usize,
    writers: Vec<Writer>,
    index: usize,
    locked: Option<(String, String)>,
}
#[derive(Default)]
pub(super) struct State {
    draft: Option<Draft>,
    job: Option<Job>,
    pub(super) answer_scope: Option<String>,
}
impl State {
    pub(super) fn open(&self) -> bool {
        self.draft.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
}

fn pick(history: &str, reply: &str, start: usize, end: usize) -> Result<String> {
    if start == end {
        return Ok(reply.to_owned());
    }
    let display = reply.replace("\r\n", "\n").replace('\n', "\r\n");
    let user = history
        .strip_suffix("\r\n\r\n")
        .and_then(|s| s.strip_suffix(&display))
        .ok_or_else(|| anyhow::anyhow!("无法核对选区，请取消选区再试。"))?;
    let offset = user.encode_utf16().count();
    let len = display.encode_utf16().count();
    ensure!(
        start >= offset && start < end && end <= offset + len,
        "只可选中本轮回复中的正文。取消选区可导出整条回复。"
    );
    let units = display
        .encode_utf16()
        .skip(start - offset)
        .take(end - start)
        .collect::<Vec<_>>();
    Ok(String::from_utf16(&units)?.replace("\r\n", "\n"))
}
fn child(root: HWND, id: usize) -> HWND {
    unsafe { GetDlgItem(root, id as i32) }
}

impl Chat {
    fn allow_export(&self) -> bool {
        !self.stream_busy()
            && !self.export.busy()
            && !self.export.open()
            && self.results.selected().is_none()
            && self.export.answer_scope.is_some()
            && !self.last_answer.trim().is_empty()
    }
    pub(super) fn export_button(&self) {
        unsafe {
            EnableWindow(child(self.hwnd, OPEN), self.allow_export() as i32);
        }
    }
    pub(super) fn draft_status(&self) {
        if let Some(draft) = self.export.draft.as_ref()
            && draft.locked.is_none()
        {
            let bytes = read(child(self.hwnd, BODY)).replace("\r\n", "\n").len();
            let limit = draft.writers[draft.index].limit();
            let warn = if bytes > limit {
                "超出上限，请精简正文。"
            } else {
                "五分钟后自动取消。"
            };
            put(
                child(self.hwnd, INFO),
                &format!(
                    "正文 {bytes} / {limit} 字节（UTF-8） · {warn}\r\n范围  {}",
                    draft.scope
                ),
            );
        }
    }
    pub(super) fn close_draft(&mut self) {
        if let Some(draft) = self.export.draft.take() {
            unsafe {
                for id in FIRST..=COMMIT {
                    ShowWindow(child(self.hwnd, id), SW_HIDE);
                }
                for id in [FORMAT, HELP, INFO, BODY, TITLE] {
                    let h = child(self.hwnd, id);
                    put(h, "");
                    SendMessageW(h, EM_EMPTYUNDOBUFFER, 0, 0);
                }
                for h in draft.restore {
                    ShowWindow(h, SW_SHOWNOACTIVATE);
                }
                self.refresh_results();
                if IsWindowVisible(self.hwnd) != 0 {
                    SetFocus(self.input);
                }
            }
        }
    }
    pub(super) fn tick_export(&mut self, scope: Option<&str>) {
        if self.export.draft.as_ref().is_some_and(|d| {
            d.started.elapsed() >= LIFETIME
                || scope != Some(&d.scope)
                || unsafe { IsWindowVisible(self.hwnd) == 0 }
        }) {
            self.close_draft();
            put(self.status, "另存草稿已关闭，未提交。");
        }
        if let Some((label, text)) = Job::poll(&mut self.export.job, scope) {
            self.result(&label, text, false);
        }
        self.export_button();
    }
    pub(super) fn export_action(
        &mut self,
        id: usize,
        name: &str,
        scope: &str,
        isolated: bool,
    ) -> Result<()> {
        let root = self.hwnd;
        let get = |n| child(root, n);
        if id == CANCEL {
            self.close_draft();
            return Ok(());
        }
        ensure!(
            !isolated || self.simulation && std::env::args().any(|a| a == "--results-test"),
            "此测试窗口禁用导出。"
        );
        self.check_project()?;
        ensure!(
            self.export.answer_scope.as_deref() == Some(scope),
            "当前范围没有可导出的回复。"
        );
        if id == OPEN {
            ensure!(
                self.allow_export() && !self.quick_open(),
                "请在本轮完成后返回对话再另存。"
            );
            let mut start = 0u32;
            let mut end = 0u32;
            unsafe {
                SendMessageW(
                    self.output,
                    EM_GETSEL,
                    (&mut start as *mut u32) as usize,
                    (&mut end as *mut u32) as isize,
                );
            }
            let selected = pick(
                &read(self.output),
                &self.last_answer,
                start as usize,
                end as usize,
            )?;
            ensure!(
                !selected.trim().is_empty() && !selected.contains('\0'),
                "选区为空或含空字符。"
            );
            let body = selected.replace("\r\n", "\n").replace('\n', "\r\n");
            ensure!(
                body.encode_utf16().count() <= 65536,
                "回复过长，请只选中要导出的段落。"
            );
            let writers = crate::extensions::export::available()?;
            let title = format!("{}的回复 第{}轮", name, self.turns);
            put(get(TITLE), &title);
            put(get(BODY), &body);
            if read(get(BODY)) != body || read(get(TITLE)) != title {
                put(get(BODY), "");
                put(get(TITLE), "");
                anyhow::bail!("草稿显示不完整，已阻止导出。");
            }
            let mut restore = vec![];
            unsafe {
                let mut h = GetWindow(root, GW_CHILD);
                while !h.is_null() {
                    if GetWindowLongW(h, GWL_STYLE) as u32 & WS_VISIBLE != 0 {
                        restore.push(h);
                    }
                    h = GetWindow(h, GW_HWNDNEXT);
                }
                for &h in &restore {
                    ShowWindow(h, SW_HIDE);
                }
                for n in FIRST..=COMMIT {
                    ShowWindow(get(n), SW_SHOWNOACTIVATE);
                }
            }
            self.export.draft = Some(Draft {
                restore,
                scope: scope.into(),
                turn: self.turns,
                started: Instant::now(),
                writers,
                index: 0,
                locked: None,
            });
        }
        let Some(draft) = self.export.draft.as_mut() else {
            return Ok(());
        };
        ensure!(
            draft.scope == scope
                && draft.turn == self.turns
                && draft.started.elapsed() < LIFETIME
                && !self.pending
                && unsafe { IsWindowVisible(root) != 0 },
            "草稿已过期，请取消后重试。"
        );
        if id == NEXT && draft.locked.is_none() {
            draft.index = (draft.index + 1) % draft.writers.len();
        }
        let writer = &draft.writers[draft.index];
        let content = || {
            (
                read(get(TITLE)).trim().to_string(),
                read(get(BODY)).replace("\r\n", "\n"),
            )
        };
        if id == REVIEW && draft.locked.take().is_none() {
            let (title, body) = content();
            writer.validate(&title, &body)?;
            draft.locked = Some((title, body));
        }
        if id == COMMIT {
            let data = content();
            ensure!(draft.locked.as_ref() == Some(&data), "请先核对草稿。");
            let job = Job::start(writer.clone(), scope.into(), data.0, data.1)?;
            self.export.job = Some(job);
            self.close_draft();
            put(self.status, "已提交到本机扩展，结果将显示在「结果」中。");
            return Ok(());
        }
        let locked = draft.locked.is_some();
        put(get(FORMAT), &writer.label());
        put(get(HELP), writer.description());
        put(
            get(REVIEW),
            if locked {
                "返回编辑"
            } else {
                "核对草稿"
            },
        );
        put(
            get(467),
            if locked {
                "正文    已锁定。需要修改请点击「返回编辑」。"
            } else {
                "正文    可编辑或删去不需要的内容。导出不会发送给模型。"
            },
        );
        if locked {
            put(
                get(INFO),
                &format!(
                    "请检查隐私内容。确认后将标题、正文（{} 字节）和当前范围交给上方扩展。\r\n范围  {scope}",
                    content().1.len()
                ),
            );
        }
        unsafe {
            for n in [TITLE, BODY] {
                SendMessageW(get(n), EM_SETREADONLY, locked as usize, 0);
            }
            EnableWindow(get(NEXT), (!locked && draft.writers.len() > 1) as i32);
            EnableWindow(get(COMMIT), locked as i32);
            if id == OPEN {
                SetFocus(get(TITLE));
            }
        }
        self.draft_status();
        Ok(())
    }
}

#[test]
fn selection_never_crosses_into_question_or_past_turns() {
    let history = "私密问题\r\n小鲸\r\n甲🌊\r\n后文\r\n\r\n";
    let offset = "私密问题\r\n小鲸\r\n".encode_utf16().count();
    let text = "甲🌊\n后文";
    assert_eq!(pick(history, text, offset, offset + 5).unwrap(), "甲🌊\n");
    assert!(pick(history, text, offset, offset + 2).is_err());
    assert!(pick(history, text, 0, offset + 1).is_err());
    assert!(pick(history, text, offset, offset + 12).is_err());
    assert_eq!(pick(history, text, 0, 0).unwrap(), text);
}

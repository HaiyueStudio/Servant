//! Native regression driven only by the packaged, synthetic test fixture.
//! It never submits a model request or reads another window.
use super::*;
use crate::{daily::Action, roles::ResultGesture};
use anyhow::Context;
use std::{io::Write, time::Duration};

pub(crate) struct Trial {
    step: u8,
    next: Instant,
    during_reply: bool,
    report: Option<String>,
    inbox: bool,
    frames: usize,
    started: Instant,
}

fn press(parent: HWND, id: usize) -> Result<()> {
    unsafe {
        let button = GetDlgItem(parent, id as i32);
        ensure!(
            !button.is_null() && IsWindowEnabled(button) != 0 && IsWindowVisible(button) != 0,
            "result control {id} unavailable"
        );
        SendMessageW(button, BM_CLICK, 0, 0);
    }
    Ok(())
}
fn marker(label: &str, hwnd: HWND) -> Result<()> {
    writeln!(std::io::stdout(), "RESULT_VIEW {label} {}", hwnd as usize)?;
    std::io::stdout().flush()?;
    Ok(())
}

impl Trial {
    pub fn new() -> Result<Self> {
        let root = std::env::current_exe()?.parent().unwrap().to_owned();
        ensure!(
            std::env::var_os("LOCALAPPDATA").as_deref() == Some(root.as_os_str())
                && root
                    .file_name()
                    .is_some_and(|s| s.to_string_lossy().starts_with("servant-results-"))
                && root.join("fixture-only").is_file(),
            "requires disposable result fixture"
        );
        let marker = root.join("with-report");
        let report = if marker.is_file() {
            ensure!(marker.metadata()?.len() <= 96);
            let game = std::fs::read_to_string(marker)?;
            ensure!(!game.is_empty() && game.chars().all(|c| c.is_alphanumeric() || c == '-'));
            Some(game)
        } else {
            None
        };
        let inbox = root.join("with-inbox").is_file();
        ensure!(!inbox || report.is_some());
        let now = Instant::now();
        Ok(Self {
            step: 0,
            next: now,
            during_reply: false,
            report,
            inbox,
            frames: 0,
            started: now,
        })
    }
    pub fn frame(&mut self, action: Option<Action>, character: &Character) {
        let expected = match character.personality.result_gesture {
            ResultGesture::Bright => Action::Pat,
            ResultGesture::Calm => Action::Ponder,
        };
        if self.step == 2 && action == Some(expected) {
            self.frames += 1;
        }
    }
    pub fn tick(&mut self, chat: &mut Chat, memory: &Memory, role: &Character) -> Result<bool> {
        ensure!(
            self.started.elapsed() < Duration::from_secs(if self.inbox { 23 } else { 16 }),
            "result trial stalled at {}",
            self.step
        );
        if Instant::now() < self.next {
            return Ok(false);
        }
        let q = chat.quick.as_ref().context("no test bubble")?;
        let body = read(q.rich);
        let nav = chat.results.nav(chat.stream_busy());
        ensure!(
            !chat.history.contains("TRAY_")
                && !chat.last_answer.contains("TRAY_")
                && !chat.user.contains("TRAY_")
                && !read(chat.output).contains("TRAY_")
        );
        let mut delay = 250;
        match self.step {
            0 => {
                if !chat.pending {
                    return Ok(false);
                }
                ensure!(chat.simulation && memory.scope == format!("{}/fixture", role.id));
                ensure!(
                    chat.tools
                        .route("/tools 监听项目 result-fixture", &memory.scope)?
                );
                delay = 15;
            }
            1 => {
                ensure!(nav.position.is_none() && !body.contains("TRAY_"));
                self.during_reply |= nav.locked && nav.unread == 2;
                if nav.locked || nav.total < 2 {
                    return Ok(false);
                }
                ensure!(
                    self.during_reply
                        && nav.unread == 2
                        && body.contains("继续吧")
                        && !body.contains("**")
                );
                put(q.input, "仅保留草稿");
                press(q.bubble, results::TOGGLE)?;
            }
            2 => {
                ensure!(
                    nav.position == Some(2)
                        && nav.unread == 1
                        && body.contains("**TRAY_LITERAL**")
                        && body.contains(r"{\object data}")
                        && body.contains("/tools 文档 TRAY_DO_NOT_RUN")
                        && body.contains("https://example.invalid/")
                        && !body.contains("午后"),
                    "literal result did not render"
                );
                if self.frames < 3 {
                    return Ok(false);
                }
                marker("bubble", q.bubble)?;
                delay = 650;
            }
            3 => press(q.bubble, results::OLDER)?,
            4 => {
                ensure!(nav.position == Some(1) && nav.unread == 0 && body.contains("开始监听"));
                press(q.bubble, results::NEWER)?;
            }
            5 => {
                ensure!(body.contains("**TRAY_LITERAL**"));
                press(q.bubble, results::TOGGLE)?;
            }
            6 => {
                ensure!(
                    nav.position.is_none()
                        && body.contains("继续吧")
                        && !body.contains("**")
                        && read(q.input) == "仅保留草稿"
                );
                press(q.bar, crate::speech::MORE)?;
            }
            7 => {
                ensure!(!q.open && read(chat.input) == "仅保留草稿");
                press(chat.hwnd, results::TOGGLE)?;
            }
            8 => {
                ensure!(
                    nav.position == Some(2) && read(chat.result_pane).contains("**TRAY_LITERAL**")
                );
                marker("panel", chat.hwnd)?;
                delay = 650;
            }
            9 => press(chat.hwnd, results::CLEAR)?,
            10 => {
                ensure!(
                    nav.total == 0
                        && read(chat.result_pane).is_empty()
                        && read(q.rich).is_empty()
                        && read(chat.output).contains("继续吧")
                        && read(chat.input) == "仅保留草稿"
                );
                ensure!(
                    chat.tools
                        .route("/tools 整理空格 TRAY_REAL    头尾  空格", &memory.scope)?
                );
                delay = 40;
            }
            11 => {
                if nav.total == 0 {
                    return Ok(false);
                }
                ensure!(
                    nav.position == Some(1)
                        && read(chat.result_pane).contains("TRAY_REAL 头尾 空格")
                        && read(chat.input) == "仅保留草稿"
                        && chat.turns == 1,
                    "foreground result"
                );
                if self.inbox {
                    ensure!(
                        chat.tools
                            .route("/tools 后台监听 result-fixture", &memory.scope)?
                    );
                    delay = 50;
                }
            }
            12 => {
                if self.inbox {
                    if nav.total < 2 {
                        return Ok(false);
                    }
                    ensure!(
                        chat.tools.listening()
                            && chat.tools.source() == Some("tools")
                            && read(chat.result_pane).contains("result-fixture · 待取 0 封"),
                        "subscription failed"
                    );
                }
                if let Some(game) = &self.report {
                    ensure!(
                        chat.tools
                            .route(&format!("/play 学习报告 {game}"), &memory.scope)?
                    );
                    delay = 40;
                }
            }
            13 => {
                if let Some(game) = &self.report {
                    let expected = if self.inbox { 3 } else { 2 };
                    if nav.total < expected {
                        return Ok(false);
                    }
                    let pane = read(chat.result_pane);
                    let trained = role.id == "whale";
                    ensure!(
                        nav.position == Some(expected)
                            && nav.total == expected
                            && pane.contains(&format!("{game} · 学习报告"))
                            && pane.contains("尚无有效对局")
                            && pane.contains("暂无训练记录") != trained
                            && pane.contains("留出 ") == trained
                            && !pane.contains("TRAY_REAL")
                            && !chat.history.contains("学习报告")
                            && !chat.last_answer.contains("学习报告")
                            && !read(chat.output).contains("学习报告")
                            && read(chat.input) == "仅保留草稿"
                            && chat.turns == 1,
                        "wrong scoped learning report for {}",
                        role.id
                    );
                    marker("report", chat.hwnd)?;
                    delay = 600;
                }
            }
            14 if self.inbox => {
                if nav.total < 4 {
                    return Ok(false);
                }
                ensure!(
                    chat.tools.source() == Some("play")
                        && chat.tools.listening()
                        && nav.total == 4
                        && nav.position == Some(3)
                        && nav.unread == 1
                        && read(chat.result_pane).contains("学习报告")
                        && chat.tools.reaction.is_none(),
                    "background notice displaced foreground"
                );
                press(chat.hwnd, results::NEWER)?;
            }
            15 if self.inbox => {
                let text = read(chat.result_pane);
                ensure!(
                    text.contains("result-fixture 有新消息 · 待取 1 封")
                        && !text.contains("PRIVATE_INBOX")
                        && read(chat.input) == "仅保留草稿"
                        && !chat.history.contains("result-fixture")
                        && chat.tools.source() == Some("play")
                        && nav.unread == 0,
                    "count-only notice"
                );
                marker("inbox", chat.hwnd)?;
                delay = 550;
            }
            16 if self.inbox => {
                if role.id == "maple" {
                    chat.tools.select(20066, &memory.scope)?;
                } else {
                    ensure!(chat.tools.route("/tools 后台状态", &memory.scope)?);
                }
            }
            17 if self.inbox => {
                ensure!(nav.total == 5 && read(chat.result_pane).contains("待取 1 封"));
                if role.id == "whale" {
                    chat.tools.select(20065, &memory.scope)?;
                } else {
                    ensure!(chat.tools.route("/tools 停止后台监听", &memory.scope)?);
                }
            }
            18 if self.inbox => {
                ensure!(
                    nav.total == 6
                        && !chat.tools.listening()
                        && chat.tools.source() == Some("play")
                        && read(chat.result_pane).contains("后台监听已停止")
                );
                ensure!(
                    chat.tools
                        .route("/tools 后台监听 result-fixture", &memory.scope)?
                );
            }
            19 if self.inbox => {
                if nav.total < 7 {
                    return Ok(false);
                }
                ensure!(
                    nav.total == 7
                        && chat.tools.listening()
                        && chat.tools.source() == Some("play")
                        && read(chat.result_pane).contains("待取 1 封")
                        && !chat.history.contains("后台监听")
                );
            }
            14 | 20 => {
                let notes: i64 = memory
                    .db
                    .query_row("SELECT count(*) FROM note", [], |r| r.get(0))?;
                ensure!(notes == 0 && chat.sources.is_empty());
                let next = crate::roles::Pack::character(if role.id == "whale" {
                    "maple"
                } else {
                    "whale"
                })?;
                let pack = crate::roles::Pack::reserve(next)?;
                chat.switch(&pack.character, &pack.atlas);
                ensure!(
                    chat.results.nav(false).total == 0
                        && chat.tools.source().is_none()
                        && !chat.tools.listening()
                        && read(chat.result_pane).is_empty()
                        && chat.history.is_empty()
                        && read(chat.input).is_empty()
                        && chat.feedback.is_none()
                        && read(chat.quick.as_ref().unwrap().rich).is_empty(),
                    "role teardown"
                );
                writeln!(
                    std::io::stdout(),
                    "PASS native results actor={} frames={} gesture={:?} literal, stream, navigation, clear, draft, text app, no notes and role teardown",
                    role.id,
                    self.frames,
                    role.personality.result_gesture
                )?;
                return Ok(true);
            }
            _ => unreachable!(),
        }
        self.next = Instant::now() + Duration::from_millis(delay);
        self.step += 1;
        Ok(false)
    }
}

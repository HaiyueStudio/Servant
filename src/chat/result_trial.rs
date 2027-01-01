//! Native regression driven only by the packaged, synthetic test fixture.
//! It never submits a model request or reads another window.
use super::*;
use crate::{daily::Action, roles::ResultGesture};
use anyhow::Context;
use std::{io::Write, time::Duration};

pub(crate) struct Trial {
    step: u8,
    export_step: u8,
    export_trial: bool,
    pub(crate) gallery: bool,
    checkpoint: Option<&'static str>,
    presented_revision: Option<i64>,
    next: Instant,
    during_reply: bool,
    report: Option<String>,
    inbox: bool,
    frames: usize,
    controller: usize,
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
        let gallery = root.join("with-gallery").is_file();
        ensure!(!gallery || inbox && root.join("with-export").is_file());
        let now = Instant::now();
        Ok(Self {
            step: 0,
            export_step: 0,
            gallery,
            checkpoint: None,
            presented_revision: None,
            export_trial: root.join("with-export").is_file(),
            next: now,
            during_reply: false,
            report,
            inbox,
            frames: 0,
            controller: 0,
            started: now,
        })
    }
    pub fn gallery_pose(
        &self,
        lib: &crate::daily::Library,
        time: f32,
    ) -> Option<(Action, crate::hya::Pose)> {
        let kind = match self.checkpoint? {
            "game" => return None,
            "review" => Action::Think,
            _ => Action::Run,
        };
        let clip = lib.clip(kind);
        Some((kind, clip.sample(time % clip.duration)))
    }
    // Report only a successfully drawn frame in our synthetic fixture.
    pub fn gallery_frame(
        &mut self,
        menu: &crate::cast::Menu,
        role: &Character,
        atlas: &Atlas,
        visible: &Atlas,
        lib: &crate::daily::Library,
    ) -> Result<()> {
        if self.gallery && self.presented_revision != Some(menu.revision) {
            self.presented_revision = Some(menu.revision);
            let value = serde_json::json!({
                "controller":self.controller,"revision":menu.revision,"actor":role.id,"skin":menu.skin,"appearance":menu.appearance,
                "visible":crc32fast::hash(&visible.rgba),"atlas":crc32fast::hash(&atlas.rgba),"run":lib.clip(Action::Run).duration,
                "think":lib.clip(Action::Think).duration,"sheets":lib.sheets.len()
            });
            writeln!(std::io::stdout(), "GALLERY_FRAME {value}")?;
            std::io::stdout().flush()?;
        }
        Ok(())
    }
    pub fn frame(&mut self, action: Option<Action>, character: &Character) {
        let expected = match character.personality.result_gesture {
            ResultGesture::Bright => Action::Pat,
            ResultGesture::Calm => Action::Ponder,
        };
        if self.gallery && self.step >= 20 && action == Some(Action::Controller) {
            self.controller += 1;
        }
        if self.step == 2 && action == Some(expected) {
            self.frames += 1;
        }
    }
    pub fn tick(&mut self, chat: &mut Chat, memory: &Memory, role: &Character) -> Result<bool> {
        ensure!(
            self.started.elapsed()
                < Duration::from_secs(if self.gallery {
                    130
                } else if self.export_trial {
                    46
                } else if self.inbox {
                    23
                } else {
                    16
                }),
            "result trial stalled at {}",
            self.step
        );
        if let Some(phase) = self.checkpoint {
            ensure!(
                memory.scope == format!("{}/fixture", role.id)
                    && read(chat.input) == "仅保留草稿"
                    && chat.turns == 1
                    && chat.last_answer.contains("继续吧")
                    && memory.recent()?.is_empty()
            );
            if phase == "review" {
                ensure!(
                    chat.export.open()
                        && chat.tools.source() == Some("tools")
                        && read(unsafe { GetDlgItem(chat.hwnd, export::BODY as i32) })
                            .contains("INERT_COMMAND")
                );
            } else if phase == "game" {
                ensure!(
                    chat.tools.listening()
                        && chat.tools.source() == Some("play")
                        && chat.tools.display.active,
                    "live game interrupted"
                );
            } else {
                ensure!(
                    chat.tools.listening()
                        && chat.tools.source() == Some("play")
                        && read(chat.result_pane).contains("学习报告")
                );
            }
            let resume = std::env::current_exe()?
                .parent()
                .unwrap()
                .join(format!("resume-{phase}-{}", role.id));
            if !resume.is_file() {
                return Ok(false);
            }
            self.checkpoint = None;
        }
        if Instant::now() < self.next {
            return Ok(false);
        }
        if self.export_trial && self.step == 10 && self.export_step < 18 {
            return self.export_tick(chat, memory, role);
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
                ensure!(unsafe {
                    IsWindowEnabled(GetDlgItem(chat.hwnd, export::OPEN as i32)) == 0
                });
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
                    if self.gallery {
                        self.checkpoint = Some("report");
                    }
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
                if self.gallery {
                    ensure!(chat.tools.route("/play 陪我玩鲸屿制造", &memory.scope)?);
                }
            }
            20 if self.gallery => {
                if self.controller < 4 {
                    return Ok(false);
                }
                self.checkpoint = Some("game");
                marker("game", chat.hwnd)?;
            }
            14 | 20 | 21 => {
                if self.gallery {
                    ensure!(
                        self.controller >= 6 && chat.tools.display.active && chat.tools.listening()
                    );
                    writeln!(
                        std::io::stdout(),
                        "PASS live game controller frames={} role={}",
                        self.controller,
                        role.id
                    )?;
                }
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

    // Drive the actual native controls. All data and scope are from --results-test.
    fn export_tick(&mut self, chat: &mut Chat, memory: &Memory, role: &Character) -> Result<bool> {
        let root = chat.hwnd;
        let field = |id| unsafe { GetDlgItem(root, id as i32) };
        let enabled = |id| unsafe { IsWindowEnabled(field(id)) != 0 };
        let tap = |id| press(root, id);
        let mut delay = 100;
        let nav = chat.results.nav(chat.stream_busy());
        ensure!(
            chat.turns == 1
                && read(chat.input) == "仅保留草稿"
                && chat.tools.source() == Some("tools")
        );
        match self.export_step {
            0 => {
                ensure!(nav.total == 0 && !chat.export.open());
                tap(export::OPEN)?;
            }
            1 => {
                ensure!(
                    chat.export.open() && !enabled(export::COMMIT),
                    "draft not open: {}",
                    read(chat.status)
                );
                let raw = read(field(export::BODY)).replace("\r\n", "\n");
                ensure!(raw.contains("继续吧") && raw == chat.last_answer.replace("\r\n", "\n"));
                ensure!(!raw.contains("TRAY_") && !raw.contains("仅保留草稿"));
                put(field(export::BODY), "NEVER_SAVED");
                tap(export::CANCEL)?;
            }
            2 => {
                ensure!(!chat.export.open() && read(field(export::BODY)).is_empty());
                tap(export::OPEN)?;
            }
            3 => {
                let body = read(field(export::BODY));
                ensure!(body.contains("继续吧") && !body.contains("NEVER_SAVED"));
                put(
                    field(export::BODY),
                    &format!("{body}\r\n\r\n/tools 点击 INERT_COMMAND | 合成正文"),
                );
                put(field(export::TITLE), "错误|标题");
                tap(export::REVIEW)?;
            }
            4 => {
                ensure!(!enabled(export::COMMIT) && read(field(export::INFO)).contains("标题"));
                put(
                    field(export::TITLE),
                    &format!("{}的午后", role.display_name),
                );
                marker("draft", root)?;
                delay = 550;
            }
            5 => tap(export::REVIEW)?,
            6 => {
                ensure!(enabled(export::COMMIT) && !enabled(export::NEXT));
                // No tool or message payload may replace the approved bytes.
                chat.local_notice("TRAY_DURING_DRAFT /tools 点击 ignored".into());
                ensure!(chat.results.selected().is_none() && chat.export.open());
                put(field(export::BODY), "altered");
                tap(export::COMMIT)?;
            }
            7 => {
                ensure!(
                    chat.export.open()
                        && !chat.export.busy()
                        && read(field(export::INFO)).contains("核对")
                );
                tap(export::REVIEW)?;
            }
            8 => {
                ensure!(!enabled(export::COMMIT));
                put(
                    field(export::BODY),
                    &format!(
                        "{}\r\n\r\n/tools 点击 INERT_COMMAND | 合成正文",
                        chat.last_answer.replace("\r\n", "\n").replace('\n', "\r\n")
                    ),
                );
                tap(export::REVIEW)?;
            }
            9 => {
                ensure!(enabled(export::COMMIT));
                ensure!(
                    chat.export_action(export::COMMIT, &role.display_name, "other/fixture", true)
                        .is_err()
                );
                let sidecar = crate::pipe::home()?.join("extensions/tools.reply");
                let original = std::fs::read(&sidecar)?;
                let mut desc: serde_json::Value = serde_json::from_slice(&original)?;
                desc["version"] = serde_json::json!("changed");
                std::fs::write(&sidecar, serde_json::to_vec(&desc)?)?;
                let blocked =
                    chat.export_action(export::COMMIT, &role.display_name, &memory.scope, true);
                std::fs::write(&sidecar, original)?;
                ensure!(blocked.is_err() && !chat.export.busy());
                tap(export::COMMIT)?;
            }
            10 | 16 => {
                if chat.export.busy() || nav.position.is_none() {
                    ensure!(
                        !chat.export.open(),
                        "submit error: {}",
                        read(field(export::INFO))
                    );
                    return Ok(false);
                }
                let message = read(chat.result_pane);
                let suffix = if self.export_step == 10 {
                    ".docx"
                } else {
                    ".xlsx"
                };
                ensure!(
                    message.contains("已生成")
                        && message.contains(suffix)
                        && !message.contains("TRAY_"),
                    "export failed: {message}"
                );
                ensure!(nav.total == if self.export_step == 10 { 2 } else { 1 });
                tap(results::CLEAR)?;
            }
            11 => {
                // Restrict the next draft to a selection within the latest reply.
                let visible = read(chat.output);
                let index = visible.rfind("继续吧").context("answer text")?;
                let offset = visible[..index].encode_utf16().count();
                unsafe {
                    SendMessageW(chat.output, EM_SETSEL, offset, (offset + 3) as isize);
                }
                tap(export::OPEN)?;
            }
            12 => {
                ensure!(
                    read(field(export::BODY)) == "继续吧",
                    "selection was not respected"
                );
                tap(export::NEXT)?;
            }
            13 => {
                put(field(export::TITLE), "今天的安排");
                put(
                    field(export::BODY),
                    "- [ ] 继续吧\r\n- [ ] =1+2\r\n- [ ] /tools 点击 INERT_COMMAND\r\n- [x] 完成事项\r\n- [ ] 继续吧",
                );
                tap(export::REVIEW)?;
            }
            14 => {
                ensure!(
                    enabled(export::COMMIT) && read(field(export::INFO)).contains(&memory.scope)
                );
                if self.gallery {
                    self.checkpoint = Some("review");
                }
                marker("review", root)?;
                delay = 550;
            }
            15 => tap(export::COMMIT)?,
            17 => {
                ensure!(
                    nav.total == 0
                        && !chat.export.open()
                        && !chat.history.contains("INERT_COMMAND")
                );
                writeln!(std::io::stdout(), "PASS reply export {}", role.id)?;
                self.export_step = 18;
                return Ok(false);
            }
            _ => unreachable!(),
        }
        self.next = Instant::now() + Duration::from_millis(delay);
        self.export_step += 1;
        Ok(false)
    }
}

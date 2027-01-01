//! One-shot local exercise. No external target, no background worker, no saved grants.
mod form;
mod guard;
mod native;
mod qa;
use crate::{
    chat::{confirm, read},
    panel::wide,
};
use form::Form;
use guard::{Check, Halt, Snapshot, reproduce};
pub use qa::Trial;
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::*,
    UI::{Input::KeyboardAndMouse::VK_ESCAPE, WindowsAndMessaging::*},
};

const FIELD: usize = 522;
const RUN: usize = 523;
const STOP: usize = 524;
const REPLAY: usize = 525;

struct Action {
    id: u64,
    observed: Snapshot,
    mode: &'static str,
    value: String,
    previous: String,
}
impl Action {
    fn prompt(&self) -> String {
        let s = self.observed;
        let guard::Area(x, y, r, b) = s.field;
        format!(
            "动作 #{}    ·    {}\n\n海月练习窗  →  回执栏\n本次将覆盖为「{}」\n\n进程 {}    窗口 {:X}    控件 {:X}\n区域 ({x}, {y})  {} × {} px    {} DPI\n观察时刻 {} ms（系统启动后）\n\n只允许本次本地填写吗？模拟项不执行真实业务。\n确认后暂时松开键鼠，按 Esc 随时中止。",
            self.id,
            self.mode,
            self.value,
            s.owner,
            s.root,
            s.edit,
            r - x,
            b - y,
            s.dpi,
            s.when
        )
    }
}
struct Flight {
    action: Action,
    origin: (i32, i32),
    dest: (i32, i32),
    input: (i32, i32),
    start: Instant,
    duration: f32,
}
// Keep the trip home purely visual, with no reference to a prior grant.
struct ReturnTrip {
    from: (i32, i32),
    to: (i32, i32),
    start: Instant,
    duration: f32,
}
fn position(from: (i32, i32), to: (i32, i32), t: f32, reduce: bool) -> (i32, i32) {
    let eased = t * t * (3. - 2. * t);
    let hop = if reduce {
        0.
    } else {
        (t * std::f32::consts::PI * 5.).sin().abs() * 10.
    };
    let mix = |a, b| a + ((b - a) as f32 * eased).round() as i32;
    (mix(from.0, to.0), mix(from.1, to.1) - hop.round() as i32)
}

pub struct Computer {
    form: Form,
    pet: HWND,
    next: u64,
    // The entire queue is this single non-cloneable slot.
    pending: Option<Flight>,
    returning: Option<ReturnTrip>,
    fixture: Option<guard::Regression>,
    outcome: Option<Check<()>>,
}
impl Computer {
    pub fn new(pet: HWND) -> anyhow::Result<Self> {
        Ok(Self {
            form: Form::new()?,
            pet,
            next: 0,
            pending: None,
            returning: None,
            fixture: None,
            outcome: None,
        })
    }
    pub fn show(&self) {
        self.form.show()
    }
    pub fn hwnd(&self) -> HWND {
        self.form.hwnd
    }
    pub fn resize(&mut self, dpi: u32) {
        self.halt(Halt::Dpi);
        self.form.layout.resize(dpi);
    }
    pub fn active(&self) -> bool {
        self.pending.is_some()
    }
    pub fn locked(&mut self) {
        self.home();
        self.halt(Halt::Locked)
    }
    pub fn intercept(&mut self, msg: &MSG) -> bool {
        if !self.active() {
            if matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_KEYDOWN) {
                self.returning = None;
            }
            return false;
        }
        match msg.message {
            WM_KEYDOWN | WM_SYSKEYDOWN if msg.wParam == VK_ESCAPE as usize => {
                self.halt(Halt::Cancelled);
                return true;
            }
            WM_LBUTTONDOWN if msg.hwnd == unsafe { GetDlgItem(self.hwnd(), STOP as i32) } => {
                self.halt(Halt::Cancelled);
                return true;
            }
            WM_KEYDOWN
            | WM_SYSKEYDOWN
            | WM_LBUTTONDOWN
            | WM_RBUTTONDOWN
            | WM_MBUTTONDOWN
            | WM_XBUTTONDOWN
            | WM_NCLBUTTONDOWN
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_POINTERDOWN
            | WM_IME_STARTCOMPOSITION => {
                self.halt(Halt::Takeover);
            }
            WM_CLOSE if msg.hwnd == self.hwnd() => self.halt(Halt::Cancelled),
            _ => {}
        }
        false
    }
    pub fn command(&mut self, id: usize, source: HWND) {
        if !matches!(id, RUN | STOP | REPLAY)
            || source.is_null()
            || unsafe { GetDlgItem(self.hwnd(), id as i32) } != source
        {
            return;
        }
        if id == STOP {
            self.halt(Halt::Cancelled);
            return;
        }
        if self.active() {
            return;
        }
        if id == REPLAY {
            if let Some(record) = self.fixture.as_ref().and_then(|r| reproduce(r.expected)) {
                let passed = record.legacy.is_ok() && record.guarded == Err(record.expected);
                let text = if passed {
                    "旧判定误放行，新判定已阻止"
                } else {
                    "回归检查未通过"
                };
                self.form.state(
                    false,
                    true,
                    &format!(
                        "模拟复现 · {}\r\n{text}。未操作桌面。",
                        record.expected.reason()
                    ),
                );
            }
            return;
        }
        let root = self.hwnd();
        if let Err(reason) = self.start(1.45, |a| confirm(root, "仅授权这一次", &a.prompt()))
        {
            self.finish(Err(reason));
        }
    }
    fn start(&mut self, duration: f32, approve: impl FnOnce(&Action) -> bool) -> Check<()> {
        if self.active() {
            return Err(Halt::Scope);
        }
        self.home();
        self.outcome = None;
        self.next += 1;
        let value = read(self.form.source);
        if value.trim().is_empty()
            || value.encode_utf16().count() > 48
            || value.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
        {
            return Err(Halt::Changed);
        }
        let observed = native::preview(self.hwnd(), self.form.field, self.pet)?;
        let action = Action {
            id: self.next,
            observed,
            mode: self.form.mode().ok_or(Halt::Scope)?,
            value,
            previous: read(self.form.field),
        };
        let start = native::area(self.pet)?;
        let dest = observed
            .form
            .beside(native::work(self.hwnd())?, (256 * observed.dpi / 96) as i32)?;
        if !approve(&action) {
            return Err(Halt::Cancelled);
        }
        let input = native::pointer()?;
        observed.check(native::preview(self.hwnd(), self.form.field, self.pet))?;
        if read(self.form.source) != action.value
            || read(self.form.field) != action.previous
            || self.form.mode() != Some(action.mode)
        {
            return Err(Halt::Changed);
        }
        self.form.state(
            true,
            false,
            &format!(
                "#{}  ·  {}   →   回执栏\r\n正在靠近。到达后会重新核对目标，按 Esc 急停。",
                action.id, action.mode
            ),
        );
        self.pending = Some(Flight {
            action,
            origin: (start.0, start.1),
            dest,
            input,
            start: Instant::now(),
            duration,
        });
        Ok(())
    }
    fn halt(&mut self, reason: Halt) {
        if self.active() {
            self.finish(Err(reason));
        }
    }
    fn home(&mut self) {
        if let Some(trip) = self.returning.take() {
            let _ = native::place(self.pet, trip.to);
        }
    }
    fn finish(&mut self, result: Check<()>) {
        if let Some(f) = self.pending.take() {
            if result.is_ok() {
                self.returning = Some(ReturnTrip {
                    from: f.dest,
                    to: f.origin,
                    start: Instant::now(),
                    duration: f.duration * 0.48,
                });
            } else {
                let _ = native::place(self.pet, f.origin);
            }
        }
        self.outcome = Some(result);
        let text = match result {
            Ok(()) => format!(
                "#{}  ·  已填写并读回核对。\r\n只更新了这张测试表单，本次授权已失效。",
                self.next
            ),
            Err(reason) => {
                if let Some(record) = reproduce(reason) {
                    self.fixture = Some(record);
                }
                let suffix = if reason == Halt::Cancelled {
                    "不会自动重试。"
                } else {
                    "请检查内容与窗口，重新预览后再确认。"
                };
                format!("#{}  ·  {}\r\n{suffix}", self.next, reason.reason())
            }
        };
        self.form.state(false, self.fixture.is_some(), &text);
    }
    // The only write capability is this exact locally created child. No keyboard,
    // mouse, global cursor, foreground routing or caller-supplied HWND.
    fn arrive(&self, f: &Flight) -> Check<()> {
        let a = &f.action;
        a.observed
            .check(native::observe(self.hwnd(), self.form.field))?;
        if read(self.form.source) != a.value
            || read(self.form.field) != a.previous
            || self.form.mode() != Some(a.mode)
        {
            return Err(Halt::Changed);
        }
        let value = wide(&a.value);
        native::focus(self.hwnd())?;
        native::check_input(f.input)?;
        if unsafe { SetWindowTextW(self.form.field, value.as_ptr()) } == 0
            || read(self.form.field) != a.value
        {
            return Err(Halt::Verify);
        }
        Ok(())
    }
    fn advance(&self, f: &Flight, reduce: bool) -> Check<bool> {
        native::focus(self.hwnd())?;
        native::check_input(f.input)?;
        let s = f.action.observed;
        if unsafe { IsWindowVisible(self.hwnd()) } == 0
            || native::area(self.hwnd())? != s.form
            || native::area(self.form.field)? != s.field
        {
            return Err(Halt::Moved);
        }
        native::unobstructed(self.hwnd(), self.form.field, s.field, self.pet)?;
        let t = (f.start.elapsed().as_secs_f32() / f.duration).min(1.);
        native::place(
            self.pet,
            position(f.origin, f.dest, (t * 1.35).min(1.), reduce),
        )?;
        if t < 1. {
            return Ok(false);
        }
        self.arrive(f)?;
        Ok(true)
    }
    pub fn tick(&mut self, reduce: bool) -> bool {
        if let Some(trip) = &self.returning {
            let t = trip.start.elapsed().as_secs_f32() / trip.duration;
            if t >= 1. {
                self.home();
                return false;
            }
            let _ = native::place(self.pet, position(trip.from, trip.to, t, reduce));
            return true;
        }
        let Some(f) = self.pending.as_ref() else {
            return false;
        };
        match self.advance(f, reduce) {
            Ok(false) => return true,
            Ok(true) => self.finish(Ok(())),
            Err(reason) => self.finish(Err(reason)),
        }
        false
    }
}

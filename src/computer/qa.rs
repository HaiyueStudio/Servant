//! Opt-in isolated --smoke --computer-test. The scripted reviewer accepts
//! only generated fixture values. It cannot approve a real panel request.
use super::*;
use crate::panel::put;
use anyhow::{Result, anyhow, ensure};
use std::{
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
};
use windows_sys::{
    Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{DefSubclassProc, SetWindowSubclass},
        },
    },
    core::w,
};

static WRITES: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
unsafe extern "system" fn count(h: HWND, m: u32, w: usize, l: isize, id: usize, _: usize) -> isize {
    if m == WM_SETTEXT {
        WRITES[id].fetch_add(1, Ordering::Relaxed);
    }
    unsafe { DefSubclassProc(h, m, w, l) }
}
fn writes() -> [usize; 2] {
    WRITES.each_ref().map(|x| x.load(Ordering::Relaxed))
}
pub struct Trial {
    decoy: HWND,
    home: guard::Area,
    completed: usize,
    waiting: bool,
    began: Instant,
    positions: usize,
}
impl Drop for Trial {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.decoy);
        }
    }
}
fn checked<T>(result: Check<T>) -> Result<T> {
    result.map_err(|e| anyhow!("computer safety check: {e:?}"))
}
impl Trial {
    pub fn new(c: &Computer) -> Result<Self> {
        c.show();
        unsafe {
            let decoy = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("EDIT"),
                w!("QA · 保持不变"),
                WS_POPUP | WS_BORDER | ES_READONLY as u32,
                10,
                10,
                160,
                30,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            ensure!(!decoy.is_null());
            for (i, h) in [c.form.field, decoy].into_iter().enumerate() {
                ensure!(SetWindowSubclass(h, Some(count), i, 0) != 0);
            }
            ShowWindow(decoy, SW_SHOWNOACTIVATE);
            println!(
                "computer test | dpi={} monitors={} pid={} scripted approvals, local test form only",
                GetDpiForWindow(c.hwnd()),
                GetSystemMetrics(SM_CMONITORS),
                std::process::id()
            );
            Ok(Self {
                decoy,
                home: checked(native::area(c.pet))?,
                completed: 0,
                waiting: false,
                began: Instant::now(),
                positions: 0,
            })
        }
    }
    fn negative(&self, c: &mut Computer) -> Result<()> {
        let baseline = checked(native::area(c.hwnd()))?;
        let area = checked(native::area(c.form.field))?;
        let home = checked(native::area(c.pet))?;
        let origin = (home.0, home.1);
        let draft = "QA only";
        put(c.form.source, draft);
        for (i, mode) in form::OPTIONS.iter().enumerate() {
            unsafe {
                SendMessageW(c.form.kind, CB_SETCURSEL, i, 0);
            }
            let denied = c.start(1., |a| {
                assert_eq!(a.mode, *mode);
                assert!(a.prompt().contains(mode));
                false
            });
            ensure!(
                denied == Err(Halt::Cancelled) && !c.active() && writes() == [0, 0],
                "denial {denied:?}"
            );
        }
        unsafe {
            SendMessageW(c.form.kind, CB_SETCURSEL, 0, 0);
        }
        ensure!(matches!(
            native::observe(c.hwnd(), self.decoy),
            Err(Halt::Scope)
        ));
        ensure!(matches!(native::focus(self.decoy), Err(Halt::Foreground)));
        println!("preapproval_writes=0 denied=4 wrong_target=blocked wrong_focus=blocked");
        let approve = |a: &Action| a.value == draft && a.mode == form::OPTIONS[0];
        checked(native::place(c.pet, (area.0, area.1)))?;
        checked(native::preview(c.hwnd(), c.form.field, c.pet))?;
        ensure!(unsafe { IsWindowVisible(c.pet) } != 0);
        checked(native::place(c.pet, origin))?;
        checked(c.start(1., approve))?;
        checked(native::place(c.hwnd(), (baseline.0 + 24, baseline.1)))?;
        c.tick(false);
        ensure!(c.outcome == Some(Err(Halt::Moved)) && !c.active());
        let fixture = c.fixture.as_ref().unwrap();
        ensure!(fixture.legacy.is_ok() && fixture.guarded == Err(fixture.expected));
        println!("redacted fixture: {fixture:?}");
        checked(native::place(c.hwnd(), (baseline.0, baseline.1)))?;
        checked(c.start(1., approve))?;
        checked(native::place(self.decoy, (area.0 + 6, area.1 + 4)))?;
        c.pending.as_mut().unwrap().start -= std::time::Duration::from_secs(2);
        c.tick(false);
        ensure!(
            c.outcome == Some(Err(Halt::Covered)),
            "overlay {:?} ",
            c.outcome
        );
        checked(native::place(self.decoy, (10, 10)))?;
        for expected in [
            Halt::Takeover,
            Halt::Scope,
            Halt::Locked,
            Halt::Dpi,
            Halt::Stale,
            Halt::Changed,
            Halt::Cancelled,
        ] {
            checked(c.start(1., approve))?;
            c.pending.as_mut().unwrap().start -= std::time::Duration::from_secs(2);
            match expected {
                Halt::Takeover => c.pending.as_mut().unwrap().input.0 += 1,
                Halt::Scope => {
                    c.pending.as_mut().unwrap().action.observed.edit = self.decoy as usize
                }
                Halt::Locked => c.locked(),
                Halt::Dpi => c.pending.as_mut().unwrap().action.observed.dpi += 48,
                Halt::Stale => {
                    let t = &mut c.pending.as_mut().unwrap().action.observed.when;
                    *t = t.wrapping_sub(guard::MAX_AGE + 1);
                }
                Halt::Changed => put(c.form.source, "edited"),
                Halt::Cancelled => {
                    let msg = MSG {
                        message: WM_KEYDOWN,
                        wParam: VK_ESCAPE as usize,
                        ..Default::default()
                    };
                    ensure!(c.intercept(&msg));
                    c.command(REPLAY, unsafe { GetDlgItem(c.hwnd(), REPLAY as i32) });
                }
                _ => unreachable!(),
            }
            c.tick(false);
            ensure!(
                c.outcome == Some(Err(expected)) && !c.active(),
                "expected {expected:?} got {:?}",
                c.outcome
            );
            put(c.form.source, draft);
        }
        ensure!(writes() == [0, 0] && read(c.form.field).is_empty());
        println!(
            "moved=blocked overlay=blocked hide_restore=ok simulated=takeover,lock,dpi,expiry,changed,escape replay_writes=0 queue=0"
        );
        Ok(())
    }
    pub fn step(&mut self, c: &mut Computer) -> Result<bool> {
        ensure!(self.began.elapsed().as_secs() < 60, "computer test timeout");
        if c.returning.is_some() {
            return Ok(false);
        }
        if c.active() {
            if let Some(f) = &c.pending {
                let pos = checked(native::area(c.pet))?;
                self.positions += usize::from((pos.0, pos.1) != f.origin);
            }
            return Ok(false);
        }
        if self.waiting {
            ensure!(
                c.outcome == Some(Ok(())),
                "trial {}: {:?}",
                self.completed + 1,
                c.outcome
            );
            ensure!(
                checked(native::area(c.pet))?.0 == self.home.0
                    && checked(native::area(c.pet))?.1 == self.home.1
            );
            self.completed += 1;
            ensure!(
                writes() == [self.completed, 0]
                    && read(self.decoy) == "QA · 保持不变"
                    && read(c.form.field) == format!("海月 · {:03}", self.completed)
            );
            if self.completed == 100 {
                ensure!(self.positions >= 100);
                println!(
                    "PASS form_writes=100 wrong_window=0 readback=100 motion_samples={}",
                    self.positions
                );
                return Ok(true);
            }
        } else {
            if self.began.elapsed().as_millis() < 400 {
                return Ok(false);
            }
            self.negative(c)?;
        }
        let text = format!("海月 · {:03}", self.completed + 1);
        put(c.form.source, &text);
        checked(c.start(if self.completed == 0 { 1.45 } else { 0.13 }, |a| {
            a.value == text && a.mode == form::OPTIONS[0]
        }))?;
        self.waiting = true;
        Ok(false)
    }
}

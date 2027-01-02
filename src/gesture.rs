//! Map normalized extension coordinates onto the desktop. Only move our own sprite.
use crate::{
    daily::{Action, Library},
    hya::Pose,
};
use std::{ptr::null_mut, time::Instant};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::ClientToScreen, UI::WindowsAndMessaging::*,
};

use crate::motion::Kind;
pub use crate::motion::Motion;
impl Motion {
    fn screen(self, origin: POINT, rect: RECT) -> (f32, f32) {
        (
            origin.x as f32 + self.x * (rect.right - rect.left) as f32,
            origin.y as f32 + self.y * (rect.bottom - rect.top) as f32,
        )
    }
    fn anchor(self, t: f32) -> f32 {
        match self.kind {
            Kind::Lift => {
                // Cross the handoff at the HYA palm change (125 ms).
                let u = ((t - 0.06) / 0.13).clamp(0., 1.);
                0.86 - 0.54 * u * u * (3. - 2. * u)
            }
            Kind::Carry | Kind::Toss => 0.32,
            Kind::Run => 0.78,
            Kind::Tap => 0.86,
            _ => 0.50,
        }
    }
    pub(crate) fn pose(self, lib: &Library, t: f32, amplitude: f32) -> (Action, Pose) {
        let plain = match self.kind {
            Kind::Ponder => Some(Action::Ponder),
            Kind::Blast => Some(Action::Blast),
            _ => None,
        };
        if let Some(k) = plain
            && !lib.legacy_layout(k)
        {
            return (k, lib.clip(k).sample(t));
        }
        let action = match self.kind {
            Kind::Think => return (Action::Think, lib.clip(Action::Think).sample(t)),
            Kind::Ponder => {
                let slot = match t.rem_euclid(3.6) {
                    v if v < 0.85 => 0.,
                    v if v < 2.1 => 1.,
                    v if v < 3.15 => 2.,
                    _ => 1.,
                };
                let mut pose = lib.clip(Action::Ponder).sample(t);
                pose.uv = [
                    (slot * 512. + 2.) / 1536.,
                    2. / 1024.,
                    508. / 1536.,
                    508. / 1024.,
                ];
                pose.placement = [
                    0.045
                        + if slot == 1. {
                            0.012 * (t * 22.).sin() * amplitude
                        } else {
                            0.
                        },
                    0.035 + 0.035 * (t * 4.).sin().abs() * amplitude,
                    0.91,
                    0.91,
                ];
                return (Action::Ponder, pose);
            }
            Kind::Run => Action::Run,
            Kind::Tap => Action::Tap,
            Kind::Blast => {
                let slot = if t < 0.36 {
                    0.
                } else if t < 1.25 || ((t * 2.6) as u32).is_multiple_of(3) {
                    1.
                } else {
                    2.
                };
                let shake = (t * 52.).sin() * 0.027 * amplitude;
                let bounce = (t * 16.).sin().abs() * 0.05 * amplitude;
                return (
                    Action::Blast,
                    Pose {
                        uv: [
                            (slot * 512. + 2.) / 1536.,
                            2. / 1024.,
                            508. / 1536.,
                            508. / 1024.,
                        ],
                        placement: [0.06 + shake, 0.085 - bounce, 0.88, 0.88],
                    },
                );
            }
            Kind::Carry => Action::Carry,
            Kind::Lift => Action::Lift,
            Kind::Toss => Action::Toss,
            Kind::Win => Action::Win,
            Kind::Sad => Action::Sad,
            Kind::Rest => Action::Ready,
            Kind::Clap => Action::Clap,
        };
        if action == Action::Win {
            return (action, lib.duel_pose(action, t, amplitude));
        }
        let mut pose = lib.clip(action).sample(match self.kind {
            Kind::Rest => 0.,
            Kind::Run | Kind::Carry => t / 1.2,
            _ => t,
        });
        if lib.legacy_layout(action) {
            let local = (pose.uv[0] * 3.).round() as usize + 3 * (pose.uv[1] * 2.).round() as usize;
            let slot = match action {
                Action::Tap => {
                    pose.placement[1] = 0.09 * (t * 17.).sin();
                    2
                }
                Action::Ready | Action::Clap => 5 + local,
                Action::Sad => {
                    if local == 3 {
                        7
                    } else {
                        2
                    }
                }
                _ => local,
            };
            let u = (slot % 4) as f32 * 313.5;
            let v = (slot / 4) as f32 * 313.5;
            pose.uv = [
                (u + 1.) / 1536.,
                (v + 1.) / 1024.,
                311.5 / 1536.,
                311.5 / 1024.,
            ];
        }
        if self.left
            && matches!(
                self.kind,
                Kind::Run | Kind::Tap | Kind::Lift | Kind::Carry | Kind::Toss
            )
        {
            pose.uv[0] += pose.uv[2];
            pose.uv[2] *= -1.;
        }
        // Preserve headroom within the transparent native window.
        pose.placement = [
            0.05,
            0.05 + pose.placement[1] * 0.90 * amplitude,
            0.90,
            0.90,
        ];
        (action, pose)
    }
}

// Keep subpixel state independent of the integer HWND. IPC positions can
// repeat or arrive in bursts; approach the latest one without extrapolating
// past a card or cell. A missing frame must not cause a huge catch-up step.
struct Glide {
    at: Instant,
    x: f32,
    y: f32,
}
impl Glide {
    fn sample(&mut self, now: Instant, target: (f32, f32), span: f32) -> (i32, i32) {
        let dt = now.saturating_duration_since(self.at).as_secs_f32();
        self.at = now;
        let dx = target.0 - self.x;
        let dy = target.1 - self.y;
        let distance = dx.hypot(dy);
        if dt > 0.25 || distance < 0.45 {
            (self.x, self.y) = target;
        } else {
            let rate = 1. - (-dt / 0.019).exp();
            let limit = span.clamp(850., 1600.) * 1.55 * dt.min(0.032);
            let k = rate.min(limit / distance);
            self.x += dx * k;
            self.y += dy * k;
        }
        (self.x.round() as i32, self.y.round() as i32)
    }
}

// Blend the contact point independently of the board pointer. Start from
// the actual anchor on interruptions, even before the last blend has ended.
struct Step {
    kind: Kind,
    start: Instant,
    from: f32,
    anchor: f32,
}
impl Step {
    fn new(m: Motion, now: Instant) -> Self {
        let anchor = m.anchor(0.);
        Self {
            kind: m.kind,
            start: now,
            from: anchor,
            anchor,
        }
    }
    fn update(&mut self, m: Motion, now: Instant) -> f32 {
        if self.kind != m.kind {
            self.from = self.anchor;
            self.kind = m.kind;
            self.start = now;
        }
        let t = now.duration_since(self.start).as_secs_f32();
        // Arrive at the lower palm before the lift itself starts.
        let duration = if self.kind == Kind::Lift { 0.06 } else { 0.12 };
        let u = (t / duration).min(1.);
        self.anchor = self.from + (m.anchor(t) - self.from) * u * u * (3. - 2. * u);
        t
    }
}

#[derive(Default)]
pub struct Follower {
    glide: Option<Glide>,
    home: Option<(i32, i32)>,
    step: Option<Step>,
}
impl Follower {
    pub fn moving(&self, now: Instant) -> bool {
        self.step.as_ref().is_some_and(|step| {
            matches!(
                step.kind,
                Kind::Run | Kind::Carry | Kind::Lift | Kind::Toss | Kind::Tap
            ) || now.duration_since(step.start).as_millis() < 180
        })
    }
    pub fn follow(
        &mut self,
        pet: HWND,
        signal: Option<(HWND, Motion)>,
        lib: &Library,
        amplitude: f32,
        now: Instant,
    ) -> Option<(Action, Pose)> {
        let mut client = RECT::default();
        let mut origin = POINT::default();
        let mut current = RECT::default();
        unsafe {
            GetWindowRect(pet, &mut current);
        }
        let Some((_, m)) = signal.filter(|(host, _)| unsafe {
            GetClientRect(*host, &mut client) != 0
                && ClientToScreen(*host, &mut origin) != 0
                && client.right > 0
                && client.bottom > 0
        }) else {
            if let Some((x, y)) = self.home.take() {
                place(pet, x, y);
            }
            self.step = None;
            self.glide = None;
            return None;
        };
        self.home.get_or_insert((current.left, current.top));
        let step = self.step.get_or_insert_with(|| Step::new(m, now));
        let t = step.update(m, now);
        let (action, mut pose) = m.pose(lib, t, amplitude);
        let n = (current.right - current.left) as f32;
        let size = (client.right as f32 * 0.102)
            .min(client.bottom as f32 * 0.17)
            .clamp(n * 0.32, n * 0.68);
        let (x, y) = m.screen(origin, client);
        let size = if matches!(m.kind, Kind::Blast | Kind::Think | Kind::Ponder) {
            (size * 1.55).min(n)
        } else {
            size
        };
        let scale = size / n;
        for v in &mut pose.placement {
            *v *= scale;
        }
        pose.placement[0] += (1. - scale) * 0.5;
        pose.placement[1] += (1. - scale) * 0.5;
        let left = x - n * 0.5;
        let top = y - (n * 0.5 + size * (step.anchor - 0.5));
        let margin = ((n - size) * 0.5) as i32;
        let lo = origin.y - margin;
        let hi = (origin.y + client.bottom + margin - n as i32).max(lo);
        let top = top.clamp(lo as f32, hi as f32);
        let path = self.glide.get_or_insert(Glide {
            at: now,
            x: left,
            y: top,
        });
        let (left, top) = path.sample(now, (left, top), client.right as f32);
        let top = top.clamp(lo, hi);
        if (left, top) != (current.left, current.top) {
            place(pet, left, top);
        }
        Some((action, pose))
    }
}
fn place(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_positions_keep_moving_and_land_without_overshoot() {
        use std::time::Duration;
        let start = Instant::now();
        let mut glide = Glide {
            at: start,
            x: 0.,
            y: 0.,
        };
        let mut prev = 0;
        for i in 1..=52 {
            let target = ((i / 2) * 20).min(400);
            let (x, y) = glide.sample(
                start + Duration::from_millis(i * 16),
                (target as f32, 0.),
                1000.,
            );
            assert_eq!(y, 0);
            assert!((prev..=target as i32).contains(&x));
            if (2..=40).contains(&i) {
                assert!((1..20).contains(&(x - prev)));
            }
            prev = x;
        }
        assert_eq!(prev, 400);
        // On resume, do not replay the path taken while hidden.
        assert_eq!(
            glide.sample(start + Duration::from_secs(2), (-200., 12.), 1000.),
            (-200, 12)
        );
    }

    #[test]
    fn contact_transitions_never_jump_even_when_interrupted() {
        use std::time::Duration;
        let start = Instant::now();
        let mut m = Motion {
            kind: Kind::Rest,
            x: 0.,
            y: 0.,
            left: false,
        };
        let mut step = Step::new(m, start);
        m.kind = Kind::Run;
        step.update(m, start);
        assert_eq!(step.anchor, 0.5);
        step.update(m, start + Duration::from_millis(60));
        assert!((step.anchor - 0.64).abs() < 0.001);
        let current = step.anchor;
        m.kind = Kind::Tap;
        step.update(m, start + Duration::from_millis(75));
        assert_eq!(step.anchor, current);
        step.update(m, start + Duration::from_millis(195));
        assert!((step.anchor - 0.86).abs() < 0.001);
    }

    #[test]
    fn lift_crosses_palm_anchor_smoothly() {
        let m = Motion {
            kind: Kind::Lift,
            x: 0.,
            y: 0.,
            left: false,
        };
        assert!((m.anchor(0.125) - 0.59).abs() < 0.001);
        let mut last = 0.86;
        for frame in 0..=14 {
            let anchor = m.anchor(frame as f32 * 0.016);
            assert!((0.0..0.1).contains(&(last - anchor)));
            last = anchor;
        }
        assert!((last - 0.32).abs() < 0.001);
    }

    #[test]
    fn normalized_screen_and_pose() -> anyhow::Result<()> {
        let lib = Library::new()?;
        let mut m = Motion {
            x: 0.25,
            y: 0.75,
            left: true,
            kind: Kind::Run,
        };
        assert_eq!(
            m.screen(
                POINT { x: -1600, y: -20 },
                RECT {
                    right: 1200,
                    bottom: 800,
                    ..Default::default()
                }
            ),
            (-1300., 580.)
        );
        for kind in [
            Kind::Run,
            Kind::Lift,
            Kind::Carry,
            Kind::Toss,
            Kind::Clap,
            Kind::Sad,
            Kind::Tap,
            Kind::Blast,
            Kind::Win,
        ] {
            m.kind = kind;
            for i in 0..70 {
                let p = m.pose(&lib, i as f32 / 24., 1.).1;
                assert!((0.0..=1.).contains(&(p.uv[0] + p.uv[2])));
                assert!((0.0..=1.).contains(&(p.uv[1] + p.uv[3])));
            }
        }
        m.x = 1.01;
        assert!(!m.valid());
        Ok(())
    }
}

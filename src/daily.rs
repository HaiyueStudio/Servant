//! Short-lived reactions. The director holds no conversation text or desktop input history.
use crate::hya::{Atlas, Clip, Pose};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Think,
    Ponder,
    Play,
    Sleep,
    Eat,
    Pat,
    Controller,
    Win,
    Praise,
    Typing,
    Run,
    Lift,
    Carry,
    Toss,
    Clap,
    Ready,
    Sad,
    Tap,
    Blast,
}
pub const MENU: [(Action, &str); 5] = [
    (Action::Think, "托腮思考"),
    (Action::Play, "抛接星星球"),
    (Action::Sleep, "打个盹"),
    (Action::Eat, "吃小饭团"),
    (Action::Pat, "摸头笑"),
];
impl Action {
    #[cfg(test)]
    pub fn page(self) -> usize {
        match self {
            Self::Win | Self::Praise => 3,
            Self::Run
            | Self::Lift
            | Self::Carry
            | Self::Toss
            | Self::Ready
            | Self::Clap
            | Self::Tap
            | Self::Sad => 5,
            Self::Blast => 6,
            Self::Ponder => 7,
            Self::Typing => 4,
            Self::Controller => 2,
            Self::Play | Self::Eat => 1,
            _ => 0,
        }
    }
    #[cfg(test)]
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Run => include_bytes!("../assets/daily/run.hya"),
            Self::Tap | Self::Lift => include_bytes!("../assets/daily/lift.hya"),
            Self::Carry => include_bytes!("../assets/daily/carry.hya"),
            Self::Toss => include_bytes!("../assets/daily/toss.hya"),
            Self::Ready | Self::Clap => include_bytes!("../assets/daily/clap.hya"),
            Self::Blast | Self::Sad => include_bytes!("../assets/daily/sad.hya"),
            Self::Typing => include_bytes!("../assets/daily/typing.hya"),
            Self::Win => include_bytes!("../assets/daily/win.hya"),
            Self::Praise => include_bytes!("../assets/daily/praise.hya"),
            Self::Controller => include_bytes!("../assets/daily/controller.hya"),
            Self::Think | Self::Ponder => include_bytes!("../assets/daily/think.hya"),
            Self::Play => include_bytes!("../assets/daily/play.hya"),
            Self::Sleep => include_bytes!("../assets/daily/sleep.hya"),
            Self::Eat => include_bytes!("../assets/daily/eat.hya"),
            Self::Pat => include_bytes!("../assets/daily/pat.hya"),
        }
    }
}
pub const SEMANTICS: [(Action, &str); 19] = [
    (Action::Think, "think"),
    (Action::Ponder, "ponder"),
    (Action::Play, "play"),
    (Action::Sleep, "sleep"),
    (Action::Eat, "eat"),
    (Action::Pat, "pat"),
    (Action::Controller, "controller"),
    (Action::Win, "celebrate"),
    (Action::Praise, "praise"),
    (Action::Typing, "typing"),
    (Action::Run, "run"),
    (Action::Lift, "lift"),
    (Action::Carry, "carry"),
    (Action::Toss, "toss"),
    (Action::Clap, "clap"),
    (Action::Ready, "ready"),
    (Action::Sad, "sad"),
    (Action::Tap, "tap"),
    (Action::Blast, "blast"),
];

#[derive(Default)]
pub struct Library {
    /// Clips authored by the asset, excluding synthesized fallback poses.
    pub(crate) declared: Vec<&'static str>,
    pub(crate) sheets: Vec<Atlas>,
    pub(crate) actions: Vec<(Action, usize, bool)>,
    pub(crate) head: [f32; 2],
    pub(crate) clips: Vec<(Action, Clip)>,
    #[cfg(test)]
    pub(crate) maple: bool,
    #[cfg(test)]
    pub(crate) pages: Option<[Atlas; 2]>,
    #[cfg(test)]
    pub(crate) pad: Option<Atlas>,
    #[cfg(test)]
    pub(crate) duel: Option<Atlas>,
    #[cfg(test)]
    pub(crate) typing: Option<Atlas>,
    #[cfg(test)]
    pub(crate) cards: Option<Atlas>,
    #[cfg(test)]
    pub(crate) blast: Option<Atlas>,
    #[cfg(test)]
    pub(crate) ponder: Option<Atlas>,
}
impl Library {
    pub fn sheet(&self, action: Action) -> usize {
        self.actions
            .iter()
            .find(|a| a.0 == action)
            .expect("resolved action")
            .1
    }
    pub fn legacy_layout(&self, action: Action) -> bool {
        self.actions
            .iter()
            .find(|a| a.0 == action)
            .is_none_or(|a| a.2)
    }
    #[cfg(test)]
    pub fn new() -> Result<Self> {
        let kinds = [
            Action::Think,
            Action::Play,
            Action::Sleep,
            Action::Eat,
            Action::Pat,
            Action::Controller,
            Action::Win,
            Action::Praise,
            Action::Typing,
            Action::Run,
            Action::Lift,
            Action::Carry,
            Action::Toss,
            Action::Clap,
            Action::Ready,
            Action::Sad,
            Action::Tap,
            Action::Blast,
            Action::Ponder,
        ];
        let clips = kinds
            .into_iter()
            .map(|kind| Ok((kind, Clip::bound(kind.bytes(), "daily", "atlas.png")?)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            clips,
            maple: false,
            pages: None,
            pad: None,
            duel: None,
            typing: None,
            cards: None,
            blast: None,
            ponder: None,
            ..Default::default()
        })
    }
    pub fn clip(&self, which: Action) -> &Clip {
        &self
            .clips
            .iter()
            .find(|v| v.0 == which)
            .expect("daily clip")
            .1
    }
    pub fn controller(&self, t: f32) -> (Action, Pose) {
        (Action::Controller, self.clip(Action::Controller).sample(t))
    }
    pub fn duel_pose(&self, action: Action, t: f32, amplitude: f32) -> Pose {
        let mut p = self.clip(action).sample(t);
        // Leave headroom for takeoff. Apply motion preferences to the HYA track,
        // not to the fixed ground offset, so reduced motion keeps both feet visible.
        let scale = if action == Action::Win { 0.91 } else { 0.95 };
        let floor = if action == Action::Win { 35. } else { 16. };
        p.placement = [
            (1. - scale) / 2.,
            floor / 512. + p.placement[1] * amplitude,
            scale,
            scale,
        ];
        p
    }
    pub fn typing(&self, t: f32, reduced: bool) -> Pose {
        let clip = self.clip(Action::Typing);
        let opened = 0.5;
        if clip.duration <= opened {
            return clip.sample(t);
        }
        // Skip the laptop opening on every subsequent cycle.
        let at = if reduced {
            opened
        } else if t >= clip.duration {
            opened + (t - opened).rem_euclid(clip.duration - opened)
        } else {
            t
        };
        clip.sample(at)
    }
    #[cfg(test)]
    pub fn clear(&mut self) {
        self.pages = None;
        self.pad = None;
        self.duel = None;
        self.typing = None;
        self.cards = None;
        self.blast = None;
        self.ponder = None;
    }
    #[cfg(test)]
    pub fn page(&mut self, role: &str, index: usize) -> Result<&Atlas> {
        let maple = match role {
            "whale" => false,
            "maple" => true,
            _ => anyhow::bail!("未知角色"),
        };
        if self.maple != maple {
            self.clear();
            self.maple = maple;
        }
        if index == 7 {
            if self.ponder.is_none() {
                let mut atlas = Atlas::decode(&source_page("ponder.png")?)?;
                if maple {
                    atlas.rgba.copy_within(1536 * 512 * 4.., 0);
                }
                self.ponder = Some(atlas);
            }
            return Ok(self.ponder.as_ref().unwrap());
        }
        if index == 6 {
            if self.blast.is_none() {
                let mut atlas = Atlas::decode(&source_page("blast.png")?)?;
                if maple {
                    atlas.rgba.copy_within(1536 * 512 * 4.., 0);
                }
                self.blast = Some(atlas);
            }
            return Ok(self.blast.as_ref().unwrap());
        }
        if index == 5 {
            if self.cards.is_none() {
                let source = Atlas::sized(&source_page("cards.png")?, 1254, 1254)?;
                // Pack one actor's two rows without resampling into the fixed GPU texture.
                let mut atlas = Atlas {
                    w: 1536,
                    h: 1024,
                    rgba: vec![0; 1536 * 1024 * 4],
                };
                let skip = usize::from(maple) * 627;
                for y in 0..627 {
                    let start = (y + skip) * 1254 * 4;
                    let dest = y * 1536 * 4;
                    atlas.rgba[dest..dest + 1254 * 4]
                        .copy_from_slice(&source.rgba[start..start + 1254 * 4]);
                }
                self.cards = Some(atlas);
            }
            return Ok(self.cards.as_ref().unwrap());
        }
        if index == 4 {
            if self.typing.is_none() {
                let mut page = Atlas::decode(&source_page("typing.png")?)?;
                let next = Atlas::decode(&source_page("typing-next.png")?)?;
                let row = 1536 * 512 * 4;
                let offset = usize::from(maple) * row;
                if maple {
                    page.rgba.copy_within(row.., 0);
                }
                page.rgba[row..].copy_from_slice(&next.rgba[offset..offset + row]);
                self.typing = Some(page);
            }
            return Ok(self.typing.as_ref().unwrap());
        }
        if index == 3 {
            if self.duel.is_none() {
                self.duel = Some(game_page(maple, true)?);
            }
            return Ok(self.duel.as_ref().unwrap());
        }
        if index == 2 {
            if self.pad.is_none() {
                self.pad = Some(game_page(maple, false)?);
            }
            return Ok(self.pad.as_ref().unwrap());
        }
        if self.pages.is_none() {
            let (one, two): (Vec<u8>, Vec<u8>) = match role {
                "whale" => (source_page("whale.png")?, source_page("whale-next.png")?),
                "maple" => (source_page("maple.png")?, source_page("maple-next.png")?),
                _ => anyhow::bail!("未知角色"),
            };
            let first = Atlas::decode(&one)?;
            let second = Atlas::decode(&two)?;
            // Keep each sequence on one texture. Release the source pages after packing.
            let pack = |order: [usize; 6]| -> Result<Atlas> {
                let mut out = Atlas {
                    w: 1536,
                    h: 1024,
                    rgba: vec![0; 1536 * 1024 * 4],
                };
                for (to, id) in order.into_iter().enumerate() {
                    let src = if id < 6 { &first } else { &second };
                    anchor(
                        src,
                        id % 6,
                        &mut out,
                        to,
                        if role == "maple" { 288 } else { 256 },
                    )?;
                }
                Ok(out)
            };
            self.pages = Some([pack([0, 6, 8, 2, 5, 11])?, pack([1, 7, 9, 3, 4, 10])?]);
        }
        Ok(&self.pages.as_ref().unwrap()[index])
    }
}
// Assemble both rows once for the active character. All six UVs stay on the
// same texture, so a gesture never needs a second upload mid-animation.
#[cfg(test)]
fn source_page(name: &str) -> Result<Vec<u8>> {
    let root = std::env::var_os("SERVANT_AVATAR_SOURCE")
        .ok_or_else(|| anyhow::anyhow!("设置 SERVANT_AVATAR_SOURCE 指向形象工程"))?;
    Ok(std::fs::read(
        std::path::PathBuf::from(root)
            .join("assets/daily")
            .join(name),
    )?)
}
#[cfg(test)]
fn game_page(maple: bool, duel: bool) -> Result<Atlas> {
    let sheets: [Vec<u8>; 2] = if duel {
        [source_page("duel.png")?, source_page("duel-between.png")?]
    } else {
        [
            source_page("controller.png")?,
            source_page("controller-between.png")?,
        ]
    };
    let mut page = Atlas {
        w: 1536,
        h: 1024,
        rgba: vec![0; 1536 * 1024 * 4],
    };
    for (row, bytes) in sheets.into_iter().enumerate() {
        let source = Atlas::decode(&bytes)?;
        for col in 0..3 {
            // Register new poses against the original shoe line. Keep the
            // airborne panda's ear, which spans two source rows.
            let (start, end, dx, dy): (i32, i32, i32, i32) = match (duel, row, col, maple) {
                (true, 0, 1, true) => (-4, 504, 0, 8),
                (true, 0, 1, false) => (0, 508, 0, 0),
                (true, 1, _, false) => (0, 504, [-7, 3, 7][col], [8, 7, 8][col]),
                (true, 1, _, true) => (0, 512, [12, 14, -1][col], [0, 0, -1][col]),
                (false, _, _, true) => (0, 512, [0, 1, -5][col], -(row as i32)),
                _ => (0, 512, 0, 0),
            };
            let bytes = (512 - dx.unsigned_abs() as usize) * 4;
            for y in start..end {
                let target = y + dy;
                if !(0..512).contains(&target) {
                    continue;
                }
                let source_y = (if maple { 512 + y } else { y }) as usize;
                let from = (source_y * 1536 + col * 512 + (-dx).max(0) as usize) * 4;
                let to =
                    ((row * 512 + target as usize) * 1536 + col * 512 + dx.max(0) as usize) * 4;
                page.rgba[to..to + bytes].copy_from_slice(&source.rgba[from..from + bytes]);
            }
        }
    }
    Ok(page)
}

// Register individual key poses at the same shoe line without stretching the artwork.
#[cfg(test)]
fn anchor(src: &Atlas, cell: usize, out: &mut Atlas, to: usize, center: i32) -> Result<()> {
    let offset =
        |tile: usize, x: usize, y: usize| ((tile / 3 * 512 + y) * 1536 + tile % 3 * 512 + x) * 4;
    let mut top = 512;
    let mut floor = 0;
    let mut left = 512;
    let mut right = 0;
    for y in 0..512 {
        for x in 0..512 {
            if src.rgba[offset(cell, x, y) + 3] > 128 {
                top = top.min(y);
                floor = y;
            }
        }
    }
    ensure!(floor > 410 && top < 110, "不完整的日常姿势");
    for y in floor - 9..=floor {
        for x in 0..512 {
            if src.rgba[offset(cell, x, y) + 3] > 128 {
                left = left.min(x);
                right = right.max(x);
            }
        }
    }
    let baseline = if center == 288 { 477 } else { 482 };
    let dy = baseline - floor as i32;
    ensure!(top as i32 + dy >= 8, "日常姿势顶部空间不足");
    let dx = center - ((left + right) / 2) as i32;
    ensure!(dx.abs() <= 60 && dy.abs() <= 42, "日常姿势偏离锚点");
    let width = (512 - dx.unsigned_abs() as usize) * 4;
    for y in 0..512 {
        let dest = y as i32 + dy;
        if !(0..512).contains(&dest) {
            continue;
        }
        let from = offset(cell, (-dx).max(0) as usize, y);
        let target = offset(to, dx.max(0) as usize, dest as usize);
        out.rgba[target..target + width].copy_from_slice(&src.rgba[from..from + width]);
    }
    Ok(())
}

fn random() -> u32 {
    let mut bytes = [0; 4];
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            4,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } == 0
    {
        u32::from_le_bytes(bytes)
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    }
}
const WAIT: Duration = Duration::from_secs(120);
#[derive(Clone, Copy)]
struct Playing {
    action: Action,
    at: Instant,
    automatic: bool,
}
pub struct Director {
    playing: Option<Playing>,
    think_at: Option<Instant>,
    writing: Option<Instant>,
    reduced: bool,
    deadline: Instant,
    previous: Option<Action>,
}
impl Director {
    pub fn new(now: Instant) -> Self {
        Self {
            playing: None,
            think_at: None,
            writing: None,
            reduced: false,
            deadline: now + WAIT,
            previous: None,
        }
    }
    pub fn touch(&mut self, now: Instant) {
        self.deadline = now + WAIT;
        if self.playing.is_some_and(|x| x.automatic) {
            self.playing = None
        }
    }
    pub fn interrupt(&mut self, now: Instant) {
        self.touch(now);
        self.playing = None;
    }
    pub fn coding(&mut self, now: Instant, active: bool, reduced: bool) {
        self.reduced = reduced;
        if active {
            self.touch(now);
            self.writing.get_or_insert(now);
        } else {
            self.writing = None;
        }
    }
    pub fn ask(&mut self, now: Instant) {
        self.interrupt(now);
        self.think_at = Some(now);
    }
    pub fn play(&mut self, action: Action, now: Instant) {
        self.touch(now);
        self.playing = Some(Playing {
            action,
            at: now,
            automatic: false,
        });
    }
    pub fn update(
        &mut self,
        now: Instant,
        pending: bool,
        blocked: bool,
        idle_allowed: bool,
        lib: &Library,
    ) -> Option<(Action, Pose)> {
        if !pending {
            self.think_at = None
        }
        if blocked {
            self.interrupt(now);
            return None;
        }
        if !idle_allowed || pending {
            self.touch(now);
        }
        if let Some(play) = self.playing {
            let t = now.duration_since(play.at).as_secs_f32();
            let clip = lib.clip(play.action);
            if t < clip.duration {
                let p = if play.action == Action::Typing {
                    lib.typing(t, self.reduced)
                } else {
                    clip.sample(t)
                };
                return Some((play.action, p));
            }
            self.playing = None;
        }
        if let Some(since) = self.writing {
            let t = now.saturating_duration_since(since).as_secs_f32();
            return Some((Action::Typing, lib.typing(t, self.reduced)));
        }
        if let Some(since) = self.think_at
            && now >= since
        {
            return Some((
                Action::Think,
                lib.clip(Action::Think)
                    .sample(now.duration_since(since).as_secs_f32()),
            ));
        }
        if now >= self.deadline {
            let choices = [Action::Play, Action::Sleep, Action::Eat];
            let mut eligible = choices.into_iter().filter(|k| Some(*k) != self.previous);
            let n = if self.previous.is_some() { 2 } else { 3 };
            let action = eligible.nth((random() % n) as usize).unwrap();
            self.previous = Some(action);
            self.deadline = now + WAIT + Duration::from_secs((random() % 121) as u64);
            self.playing = Some(Playing {
                action,
                at: now,
                automatic: true,
            });
            return Some((action, lib.clip(action).sample(0.)));
        }
        None
    }
}

#[cfg(test)]
fn head(role: &str, point: isize, shown: Option<(Pose, i32)>) -> Option<f32> {
    head_at(
        [if role == "maple" { 0.56 } else { 0.5 }, 0.225],
        point,
        shown,
    )
}
pub fn head_at([center, cy]: [f32; 2], point: isize, shown: Option<(Pose, i32)>) -> Option<f32> {
    let (pose, n) = shown?;
    let x = ((point as i16) as f32 / n as f32 - pose.placement[0]) / pose.placement[2];
    let y = (((point >> 16) as i16) as f32 / n as f32 - pose.placement[1]) / pose.placement[3];

    ((x - center).abs() <= 0.26 && (cy - 0.195..cy + 0.2).contains(&y)).then_some(x)
}

#[derive(Default)]
pub struct Stroke {
    origin: Option<(Instant, f32)>,
    peak: Option<f32>,
    last: Option<Instant>,
}
impl Stroke {
    // A deliberate back-and-forth over the opaque forehead. No global mouse hook.
    pub fn feed(&mut self, now: Instant, x: Option<f32>) -> bool {
        let Some(x) = x else {
            self.origin = None;
            self.peak = None;
            return false;
        };
        if self
            .last
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(1800))
        {
            return false;
        }
        if self
            .origin
            .is_none_or(|(t, _)| now.duration_since(t) > Duration::from_millis(1400))
        {
            self.origin = Some((now, x));
            self.peak = None;
            return false;
        }
        let (_, start) = self.origin.unwrap();
        if let Some(peak) = self.peak {
            let d = (peak - start).signum();
            if (peak - x) * d >= 0.105 {
                self.origin = None;
                self.peak = None;
                self.last = Some(now);
                return true;
            }
            if (x - peak) * d > 0. {
                self.peak = Some(x);
            }
        } else if (x - start).abs() >= 0.105 {
            self.peak = Some(x)
        }
        false
    }
}

// Isolated preview. Count only poses actually presented by the native renderer.
pub enum Step {
    Frame(Action, Pose),
    Switch,
    End,
}
pub struct Showcase {
    fast: bool,
    index: usize,
    start: Option<Instant>,
    cells: u8,
}
impl Showcase {
    pub fn new(fast: bool) -> Self {
        Self {
            fast,
            index: 0,
            start: None,
            cells: 0,
        }
    }
    pub fn present(&mut self, pose: Pose) {
        let cell = (pose.uv[0] * 3.).round() as u8 + 3 * (pose.uv[1] * 2.).round() as u8;
        self.cells |= 1 << cell;
    }
    pub fn step(&mut self, role: &str, lib: &Library, now: Instant) -> Result<Step> {
        let i = self.index % MENU.len();
        let action = MENU[i].0;
        let clip = lib.clip(action);
        let rate = match (self.fast, action) {
            (true, Action::Sleep) => 6.,
            (false, Action::Sleep) => 3.,
            (true, _) => 2.,
            _ => 1.,
        };
        let t = now
            .duration_since(*self.start.get_or_insert(now))
            .as_secs_f32()
            * rate;
        if t < clip.duration {
            return Ok(Step::Frame(action, clip.sample(t)));
        }
        println!(
            "daily role={role} action={action:?} cells={:06b}",
            self.cells
        );
        if self.fast {
            ensure!(
                self.cells == [3, 7, 12, 56, 48][i],
                "missing pose {role} {action:?}"
            );
            ensure!(
                role == if self.index < MENU.len() {
                    "whale"
                } else {
                    "maple"
                },
                "role mismatch"
            );
        }
        self.start = None;
        self.index += 1;
        self.cells = 0;
        if self.index == MENU.len() {
            return Ok(Step::Switch);
        }
        if self.index == 2 * MENU.len() {
            if self.fast {
                println!("PASS daily roles=2 actions=10 poses=24");
            }
            return Ok(Step::End);
        }
        self.step(role, lib, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires SERVANT_AVATAR_SOURCE"]
    fn duel_poses_and_lines() -> Result<()> {
        let mut lib = Library::new()?;
        for role in ["whale", "maple"] {
            let page = lib.page(role, 3)?;
            assert_eq!((page.w, page.h), (1536, 1024));
            assert_eq!(page.rgba[3], 0);
            for (action, cell) in [(Action::Win, 1), (Action::Praise, 2)] {
                let start = lib.duel_pose(action, 0., 1.);
                let peak = lib.duel_pose(action, 0.5, 1.);
                assert_eq!((peak.uv[0] * 3.).round() as u32, cell);
                assert_eq!(peak.uv[1], 0.);
                assert!(peak.placement[1] < start.placement[1]);
                assert_eq!(lib.duel_pose(action, 0.5, 0.).placement, start.placement);
                assert!(lib.page(role, 3)?.hit(peak, 0.5, 0.4));
                for frame in 0..=66 {
                    let pose = lib.duel_pose(action, frame as f32 / 24., 1.);
                    assert!(pose.placement[1] >= 0. && pose.placement[1] + pose.placement[3] <= 1.);
                }
            }
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires SERVANT_AVATAR_SOURCE"]
    fn game_frames_are_registered_and_complete() -> Result<()> {
        let mut lib = Library::new()?;
        for role in ["whale", "maple", "whale"] {
            for (action, expected) in [
                (Action::Controller, 0b111111),
                (Action::Typing, 0b111111),
                (Action::Win, 0b011011),
                (Action::Praise, 0b100101),
            ] {
                let mut seen = 0;
                let frames = (lib.clip(action).duration * 24.).round() as usize;
                for f in 0..=frames {
                    let t = f as f32 / 24.;
                    let p = if action == Action::Typing {
                        lib.typing(t, false)
                    } else if action == Action::Controller {
                        lib.controller(t).1
                    } else {
                        lib.duel_pose(action, t, 1.)
                    };
                    let col = (p.uv[0] * 3.).round() as usize;
                    let row = (p.uv[1] * 2.).round() as usize;
                    let bit = 1 << (row * 3 + col);
                    if seen & bit != 0 {
                        continue;
                    }
                    seen |= bit;
                    let a = lib.page(role, action.page())?;
                    assert!(a.hit(p, 0.5, 0.45));
                    assert!(!a.hit(p, 0.03, 0.03));
                    // Check for foreign artwork across a packed cell boundary.
                    for y in [0, 511] {
                        let base = ((row * 512 + y) * 1536 + col * 512) * 4;
                        assert!(
                            a.rgba[base..base + 2048]
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .all(|c| c[3] < 100),
                            "{role} {action:?} {col},{row} y={y}"
                        );
                    }
                    // Hair is blue, panda fur is orange. Verify the selected
                    // role even when the two atlases share identical UVs.
                    let top = ((row * 512 + 115) * 1536 + col * 512 + 256) * 4;
                    let rgb = &a.rgba[top..top + 3];
                    assert_eq!(
                        rgb[0] > rgb[2],
                        role == "maple",
                        "{role} {action:?} {col},{row} {rgb:?}"
                    );
                }
                assert_eq!(seen, expected);
                let clip = lib.clip(action);
                if clip.is_loop() {
                    assert_eq!(clip.sample(0.), clip.sample(clip.duration));
                    assert_eq!(clip.sample(0.).uv, clip.sample(clip.duration - 0.001).uv);
                }
            }
        }
        Ok(())
    }
    #[test]
    fn typing_opens_once_pauses_and_stops() -> Result<()> {
        let lib = Library::new()?;
        let t = Instant::now();
        let mut d = Director::new(t);
        d.ask(t);
        let mut step = |ms, active, reduced| {
            let at = t + Duration::from_millis(ms);
            d.coding(at, active, reduced);
            d.update(at, false, false, false, &lib)
        };
        let start = step(0, true, false).unwrap();
        assert_eq!(start.0, Action::Typing);
        assert_eq!(start.1.uv[0], 0.);
        let pause = step(3000, true, false).unwrap().1;
        assert_eq!(pause.uv[1], 0.5);
        assert!(pause.uv[0] > 0.6);
        assert_eq!(step(8000, true, false).unwrap().1, lib.typing(0.5, false));
        assert_eq!(step(9300, true, true), step(17000, true, true));
        assert!(step(17100, false, false).is_none());
        assert_eq!(step(18000, true, false).unwrap(), start);
        Ok(())
    }
    #[test]
    fn idle_timing_priority_and_variety() -> Result<()> {
        let t = Instant::now();
        let lib = Library::new()?;
        let mut d = Director::new(t);
        let at = |secs| t + Duration::from_secs(secs);
        assert!(d.update(at(119), false, false, true, &lib).is_none());
        let first = d.update(at(120), false, false, true, &lib).unwrap().0;
        assert!(matches!(first, Action::Sleep | Action::Play | Action::Eat));
        assert!(d.update(at(121), false, true, true, &lib).is_none());
        assert!(d.update(at(241), false, false, false, &lib).is_none());
        assert!(d.update(at(360), false, false, true, &lib).is_none());
        let second = d.update(at(361), false, false, true, &lib).unwrap().0;
        assert_ne!(second, first);
        assert!((at(481)..=at(601)).contains(&d.deadline));
        assert_ne!(
            d.update(at(601), false, false, true, &lib).unwrap().0,
            second
        );
        d.touch(at(602));
        assert!(d.update(at(602), false, false, true, &lib).is_none());
        Ok(())
    }
    #[test]
    fn pending_only_and_return_from_pat() -> Result<()> {
        let t = Instant::now();
        let lib = Library::new()?;
        let mut d = Director::new(t);
        let at = |secs| t + Duration::from_secs(secs);

        d.ask(t);
        assert_eq!(
            d.update(t, true, false, true, &lib).unwrap().0,
            Action::Think
        );
        assert_eq!(
            d.update(at(3), true, false, true, &lib).unwrap().0,
            Action::Think
        );
        assert!(d.update(at(4), false, false, true, &lib).is_none());
        d.ask(at(5));
        assert_eq!(
            d.update(at(5), true, false, true, &lib).unwrap().0,
            Action::Think
        );
        d.play(Action::Pat, at(6));
        assert_eq!(
            d.update(at(6), true, false, false, &lib).unwrap().0,
            Action::Pat
        );
        assert_eq!(
            d.update(at(8), true, false, true, &lib).unwrap().0,
            Action::Think
        );
        assert!(d.update(at(9), true, true, true, &lib).is_none());
        assert!(d.update(at(10), false, false, true, &lib).is_none());
        Ok(())
    }
    #[test]
    fn stroke_requires_reversal_and_has_cooldown() {
        let mut s = Stroke::default();
        let t = Instant::now();
        let mut slide = |ms, x| s.feed(t + Duration::from_millis(ms), Some(x));
        assert!(!slide(0, 0.32));
        assert!(!slide(100, 0.48));
        assert!(!slide(200, 0.68));
        assert!(!slide(300, 0.66));
        assert!(slide(400, 0.46));
        assert!(!slide(500, 0.68));
        assert!(!slide(600, 0.46));
        assert!(!slide(2300, 0.61));
        assert!(!slide(2500, 0.42));
        assert!(!slide(4500, 0.61));
        let pose = Pose {
            placement: [0., 0.02, 1., 1.],
            uv: [0.; 4],
        };
        for n in [192, 256, 384, 512] {
            let point = |y| ((n / 2) | (y << 16)) as isize;
            assert!(head("whale", point(n / 4), Some((pose, n))).is_some());
            assert!(head("maple", point(n * 2 / 3), Some((pose, n))).is_none());
        }
    }
    #[test]
    #[ignore = "requires SERVANT_AVATAR_SOURCE"]
    fn registered_transparent_pages() -> Result<()> {
        let mut library = Library::new()?;
        for role in ["whale", "maple"] {
            library.clear();
            for page in 0..2 {
                let a = library.page(role, page)?;
                for cell in 0..6 {
                    let pose = Pose {
                        placement: [0., 0., 1., 1.],
                        uv: [(cell % 3) as f32 / 3., (cell / 3) as f32 / 2., 1. / 3., 0.5],
                    };
                    assert!(a.hit(pose, 0.5, 0.25) && a.hit(pose, 0.5, 0.6));
                    assert!(!a.hit(pose, 0.01, 0.01) && !a.hit(pose, 0.97, 0.97));
                    let row = |y: usize| {
                        (0..512).any(|x| {
                            a.rgba[((cell / 3 * 512 + y) * 1536 + cell % 3 * 512 + x) * 4 + 3] > 128
                        })
                    };
                    let bottom = (0..512).rev().find(|&y| row(y)).unwrap();
                    println!("{role} {page}:{cell} floor={bottom}");
                    assert_eq!(bottom, if role == "maple" { 477 } else { 482 });
                    assert!(!row(0));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "daily_preview.rs"]
mod preview;

use crate::{
    gaps::Journal,
    links,
    memory::now,
    pipe::{self, Input, Server},
    tasks::{Packet, Target, Tasks},
};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    System::Diagnostics::Debug::MessageBeep,
    UI::{
        Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState},
        WindowsAndMessaging::MB_OK,
    },
};

pub struct Monitor {
    server: Server,
    pub tasks: Tasks,
    pub journal: Journal,
    pub suggested: bool,
    pub missed_gaps: u32,
    pub scheduled_quiet: bool,
    studio_enabled: bool,
    shows: std::collections::VecDeque<(usize, crate::presentation::Action, Option<u64>)>,
    last_alert: Option<Instant>,
}

impl Monitor {
    pub fn open(role: &str) -> Result<Self> {
        let home = pipe::home()?;
        Self::open_at(&home, role)
    }
    pub fn switch(&mut self, role: &str) -> Result<()> {
        self.journal.select(role)?;
        self.shows.clear();
        self.suggested = false;
        self.missed_gaps = 0;
        Ok(())
    }
    pub(crate) fn open_at(home: &std::path::Path, role: &str) -> Result<Self> {
        let server = Server::new(home)?;
        let journal = Journal::open(&home.join("activity.sqlite3"), role)?;
        journal.list(now())?;
        Ok(Self {
            server,
            tasks: Tasks::default(),
            journal,
            suggested: false,
            missed_gaps: 0,
            scheduled_quiet: false,
            studio_enabled: true,
            shows: Default::default(),
            last_alert: None,
        })
    }
    pub fn take_show(&mut self) -> Option<crate::presentation::Action> {
        while let Some((_, action, deadline)) = self.shows.pop_front() {
            if fresh(deadline) {
                return Some(action);
            }
        }
        None
    }
    pub fn navigate(&self, target: &Target) -> Result<()> {
        ensure!(!target.harness, "独立 Harness 请回到原会话查看。");
        ensure!(
            self.tasks.list().contains(target),
            "该任务已改变，请重新选择"
        );
        match target.peer {
            Some(peer) => self.server.navigate(peer, &target.project, &target.row.id),
            None => links::thread(&target.row.session),
        }
    }
    pub fn enable_studio(&mut self, enabled: bool) {
        if self.studio_enabled && !enabled {
            self.tasks.clear_studio();
        }
        self.studio_enabled = enabled;
    }
    pub fn tick(&mut self) -> Result<bool> {
        self.tick_with(|| {
            notify_windows();
        })
    }
    fn tick_with(&mut self, play: impl FnOnce()) -> Result<bool> {
        let mut signal = false;
        for item in self.server.poll() {
            match item {
                Input::Closed(peer) => {
                    self.tasks.disconnect(peer);
                    self.shows.retain(|(p, _, _)| *p != peer);
                }
                Input::Data(peer, bytes) => {
                    let Ok(event) = Packet::parse(&bytes) else {
                        continue;
                    };
                    if self.tasks.harness_peer(peer) && !matches!(event, Packet::Harness { .. }) {
                        continue;
                    }
                    match event {
                        Packet::Harness {
                            seq,
                            project,
                            rows,
                            show,
                            until,
                            ..
                        } => {
                            let valid = self.tasks.accept_harness(peer, seq, project, rows);
                            if let Some(action) = show {
                                let ok = valid
                                    && fresh(until)
                                    && !self.journal.quiet
                                    && !self.scheduled_quiet
                                    && self.shows.len() < 8;
                                if self.server.ack(peer, seq, ok).is_ok() && ok {
                                    self.shows.push_back((peer, action, until));
                                }
                            }
                        }
                        Packet::Gap { .. } => match self.journal.record(&event, now()) {
                            Ok(suggest) => self.suggested |= suggest,
                            Err(_) => self.missed_gaps = self.missed_gaps.saturating_add(1),
                        },
                        Packet::Codex { .. } => continue, // Legacy pipe packets have no project identity.
                        Packet::Studio { .. } => {
                            if self.studio_enabled {
                                signal |= self.tasks.update(peer, event);
                            }
                        }
                    }
                }
            }
        }
        if self.journal.quiet || self.scheduled_quiet {
            self.shows.clear();
        }
        let (wave, sound) = alerts(
            signal,
            self.journal.quiet || self.scheduled_quiet,
            self.journal.sound,
            self.last_alert.map(|at| at.elapsed()),
        );
        if !wave {
            return Ok(false);
        }
        self.last_alert = Some(Instant::now());
        if sound {
            play();
        }
        Ok(true)
    }
}

fn fresh(until: Option<u64>) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    until.is_some_and(|deadline| deadline > now && deadline <= now + 1200)
}

fn notify_windows() -> bool {
    let mut status = 0;
    unsafe {
        let hr = SHQueryUserNotificationState(&mut status);
        #[cfg(test)]
        println!("SHQueryUserNotificationState HRESULT={hr} state={status}");
        if hr >= 0 && status == QUNS_ACCEPTS_NOTIFICATIONS {
            let played = MessageBeep(MB_OK);
            #[cfg(test)]
            println!("MessageBeep result={played}");
            return played != 0;
        }
    }
    false
}

fn alerts(signal: bool, quiet: bool, sound: bool, since: Option<Duration>) -> (bool, bool) {
    let wave = signal && !quiet && since.is_none_or(|d| d >= Duration::from_secs(2));
    (wave, wave && sound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::State;
    #[test]
    fn rejects_expired_effect_and_replayed_packet() -> Result<()> {
        let milliseconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as u64;
        assert!(
            !fresh(None) && !fresh(Some(milliseconds - 400)) && !fresh(Some(milliseconds + 60000))
        );
        assert!(fresh(Some(milliseconds + 1100)));
        let dir = std::env::temp_dir().join(format!("pet-deadline-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let mut m = Monitor::open_at(&dir, "whale")?;
        m.shows.push_back((
            3,
            crate::presentation::Action::Wave {},
            Some(milliseconds - 300),
        ));
        assert!(m.take_show().is_none());
        m.shows.push_back((
            3,
            crate::presentation::Action::Wave {},
            Some(milliseconds + 1100),
        ));
        m.scheduled_quiet = true;
        m.tick()?;
        assert!(m.take_show().is_none());
        drop(m);
        for f in std::fs::read_dir(&dir)? {
            std::fs::remove_file(f?.path())?;
        }
        std::fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn switch_preserves_task_and_quiet_but_isolates_gaps() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("pet-roles-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let mut m = Monitor::open_at(&dir, "whale")?;
        m.journal.configure(true, false, true)?;
        let packet = |line: &str| Packet::parse(line.as_bytes()).unwrap();
        m.journal.record(
            &packet(
                include_str!("../tests/fixtures/gaps.jsonl")
                    .lines()
                    .next()
                    .unwrap(),
            ),
            now(),
        )?;
        m.tasks.update(
            1,
            packet(
                include_str!("../tests/fixtures/studio.jsonl")
                    .lines()
                    .nth(1)
                    .unwrap(),
            ),
        );
        let before = m.tasks.list();
        m.switch("maple")?;
        assert!(m.journal.quiet && !m.journal.enabled && m.journal.list(now())?.is_empty());
        assert_eq!(before, m.tasks.list());
        assert_eq!(m.journal.selected()?, "maple");
        m.switch("whale")?;
        assert!(m.journal.enabled && m.journal.list(now())?.len() == 1);
        drop(m);
        std::fs::remove_file(dir.join("activity.sqlite3"))?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }
    /// Opt in explicitly. This test sends a single generated marker to the signed-in backend.
    #[test]
    #[ignore = "requires a logged-in AIStudio Codex backend and one live model turn"]
    fn studio_live() -> Result<()> {
        use std::{
            fs,
            process::{Command, Stdio},
        };
        let dir = std::env::temp_dir().join(format!("pet-studio-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let mut m = Monitor::open_at(&dir, "qa")?;
        let mut child = Command::new("node")
            .current_dir(std::env::var("PET_STUDIO_ROOT")?)
            .args(["--input-type=module", "-"])
            .env("PET_QA_PIPE", &dir)
            .stdin(Stdio::from(fs::File::open("tools/studio-live.mjs")?))
            .spawn()?;
        let start = Instant::now();
        let mut seen = std::collections::HashSet::new();
        let mut alerts = 0;
        let mut concurrent = 0;
        let triple = std::env::var("PET_LIVE_TRIPLE").is_ok_and(|v| v == "1");
        let result = loop {
            alerts += usize::from(m.tick()?);
            let rows = m.tasks.list();
            concurrent = concurrent.max(rows.len());
            for row in rows {
                if seen.insert((row.project.clone(), row.row.state)) {
                    println!("Pet received {:?} active={concurrent}", row.row.state);
                    m.navigate(&row)?;
                }
            }
            if let Some(exit) = child.try_wait()? {
                break exit;
            }
            if start.elapsed() > Duration::from_secs(130) {
                let _ = child.kill();
                break child.wait()?;
            }
            std::thread::sleep(Duration::from_millis(16));
        };
        drop(m);
        fs::remove_file(dir.join("activity.sqlite3"))?;
        fs::remove_dir(dir)?;
        let count = |s| seen.iter().filter(|(_, state)| *state == s).count();
        println!("concurrent={concurrent} alerts={alerts}");
        ensure!(
            result.success()
                && concurrent == if triple { 3 } else { 1 }
                && count(State::Running) == concurrent
                && count(State::Blocked) == if triple { 2 } else { 1 }
                && count(State::Cancelled) == usize::from(triple)
                && alerts == 0,
            "live roundtrip failed"
        );
        Ok(())
    }
    #[test]
    fn alert_policy() {
        assert_eq!(alerts(true, false, true, None), (true, true));
        assert_eq!(alerts(true, false, false, None), (true, false));
        assert_eq!(alerts(true, true, true, None), (false, false));
        assert_eq!(alerts(false, false, true, None), (false, false));
        assert_eq!(
            alerts(true, false, true, Some(Duration::from_secs(1))),
            (false, false)
        );
    }
    #[test]
    #[ignore = "requests one Windows system sound only if notification state allows it"]
    fn windows_beep() -> Result<()> {
        ensure!(
            notify_windows(),
            "Windows suppressed or could not play the sound"
        );
        println!("MessageBeep accepted by Windows");
        Ok(())
    }
    #[test]
    fn failed_gap_does_not_drop_task_events_in_same_batch() -> Result<()> {
        use std::{fs, io::Write};
        let dir = std::env::temp_dir().join(format!("pet-gap-fault-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let mut m = Monitor::open_at(&dir, "qa")?;
        m.journal.configure(true, false, false)?;
        m.journal.db.execute_batch(
            "CREATE TRIGGER fails BEFORE INSERT ON gap BEGIN SELECT RAISE(ABORT,'failed'); END;",
        )?;
        let peer: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("listener.json"))?)?;
        let mut pipe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(peer["pipe"].as_str().unwrap())?;
        let gap = include_str!("../tests/fixtures/gaps.jsonl")
            .lines()
            .next()
            .unwrap();
        let rows = include_str!("../tests/fixtures/studio.jsonl")
            .lines()
            .take(3)
            .collect::<Vec<_>>()
            .join("\n");
        writeln!(pipe, "{gap}\n{rows}")?;
        assert!(m.tick_with(|| {})?);
        assert_eq!(m.missed_gaps, 1);
        assert!(m.tasks.online());
        drop((pipe, m));
        fs::remove_file(dir.join("activity.sqlite3"))?;
        fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn count_wave_and_audio_dispatch() -> Result<()> {
        use std::{fs, io::Write};
        let dir = std::env::temp_dir().join(format!("pet-alerts-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let mut m = Monitor::open_at(&dir, "qa")?;
        let peer: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("listener.json"))?)?;
        let lines: Vec<_> = include_str!("../tests/fixtures/studio.jsonl")
            .lines()
            .collect();
        for (sound, quiet, expected) in [
            (true, false, (1, 1)),
            (false, false, (1, 0)),
            (true, true, (0, 0)),
        ] {
            m.journal.configure(false, sound, quiet)?;
            m.last_alert = None;
            let mut pipe = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(peer["pipe"].as_str().unwrap())?;
            let mut counts = (0, 0);
            for i in [0, 1, 2]
                .into_iter()
                .chain([2, 1].into_iter().cycle().take(200))
                .chain([3, 4, 5])
            {
                writeln!(pipe, "{}", lines[i])?;
                counts.0 += usize::from(m.tick_with(|| counts.1 += 1)?);
            }
            drop(pipe);
            assert_eq!(counts, expected);
            assert!(!m.tick()?);
            assert!(m.tasks.list().is_empty());
            println!("sound={sound} quiet={quiet} dispatch={counts:?}");
        }
        drop(m);
        fs::remove_file(dir.join("activity.sqlite3"))?;
        fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    #[ignore = "requires built Studio bridge and release Pet executable"]
    fn live_adapters() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("haiyue-m02-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let home = dir.join("HaiyuePet");
        let mut m = Monitor::open_at(&home, "qa")?;
        m.journal.configure(true, false, false)?;
        let mut child = std::process::Command::new("node")
            .args(["tools/check-ipc.mjs", "target/release/haiyue-pet.exe"])
            .env("LOCALAPPDATA", &dir)
            .spawn()?;
        let start = Instant::now();
        let (mut jumped, mut withdrawn, mut alerts) = (false, false, 0);
        loop {
            alerts += usize::from(m.tick()?);
            let rows = m.tasks.list();
            if !jumped
                && let Some(r) = rows
                    .iter()
                    .find(|r| r.peer.is_some() && r.row.state == State::Waiting)
            {
                m.navigate(r)?;
                jumped = true;
            }
            withdrawn |= jumped && m.tasks.online() && rows.is_empty();
            if let Some(exit) = child.try_wait()? {
                ensure!(exit.success(), "fixture failed");
                break;
            }
            if start.elapsed() > Duration::from_secs(20) {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("IPC timeout");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        m.tick()?;
        assert!(jumped && withdrawn && !m.tasks.online());
        assert_eq!(alerts, 1);
        let rows = m.tasks.list();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].row.state, State::Ended);
        assert_eq!(rows[1].row.state, State::Cancelled);
        assert!(m.suggested);
        drop(m);
        let db = home.join("activity.sqlite3");
        let journal = Journal::open(&db, "qa")?;
        let groups = journal.list(now())?;
        assert_eq!(groups.len(), 2);
        assert!(groups[0].contains("3 次"));
        assert!(groups[1].contains("1 次"));
        journal.clear()?;
        assert!(journal.list(now())?.is_empty());
        drop(journal);
        std::fs::remove_file(db)?;
        std::fs::remove_dir(home)?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }
}

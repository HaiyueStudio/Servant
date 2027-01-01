//! The isolated Windows test uses the same menu operations, actor scopes and renderer.
use crate::{
    cast::{Menu, Op},
    memory::Memory,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
pub enum Step {
    Send(Op),
    Wait,
    Done,
}
pub struct Probe {
    pub dir: PathBuf,
    phase: String,
    index: usize,
    previous: usize,
    poses: usize,
}
const S: &str = "haiyue.swordsman";
const W: &str = "haiyue.whale";
const M: &str = "haiyue.maple";
impl Probe {
    pub fn from_args() -> Result<Option<Self>> {
        if std::env::args().nth(1).as_deref() != Some("--avatar-qa") {
            return Ok(None);
        }
        let phase = std::env::args().nth(2).context("missing test phase")?;
        let dir = std::env::temp_dir().join("pet-avatar-fixture");
        if phase == "appearance" || phase == "install" || phase == "safe" {
            std::fs::create_dir(&dir)?;
            std::fs::write(dir.join("fixture"), b"offline-avatar-only")?;
        }
        crate::wardrobe::regular(&dir, true)?;
        ensure!(std::fs::read(dir.join("fixture"))? == b"offline-avatar-only");
        Ok(Some(Self {
            dir,
            phase,
            index: 0,
            previous: 0,
            poses: 0,
        }))
    }
    pub fn sample(
        &self,
        lib: &crate::daily::Library,
    ) -> Option<(crate::daily::Action, crate::hya::Pose)> {
        if self.phase != "motion" || self.poses >= 30 {
            return None;
        }
        use crate::daily::Action::*;
        let key = [
            Think, Play, Sleep, Eat, Pat, Typing, Controller, Win, Praise, Run,
        ][self.poses / 3];
        let t = lib.clip(key).duration * [0.08, 0.44, 0.77][self.poses % 3];
        if key == Run {
            let m: crate::gesture::Motion =
                serde_json::from_str(r#"{"kind":"run","x":0.5,"y":0.4,"left":false}"#).ok()?;
            return Some(m.pose(lib, t, 1.));
        }
        let p = match key {
            Win | Praise => lib.duel_pose(key, t, 1.),
            Typing => lib.typing(t, false),
            _ => lib.clip(key).sample(t),
        };
        Some((key, p))
    }
    pub fn presented(&mut self) {
        self.poses += 1;
    }
    pub fn memory(&self, id: &str) -> Result<Memory> {
        Memory::open(&self.dir.join("synthetic.sqlite3"), id)
    }
    pub fn step(&mut self, m: &Menu, id: &str, db: &mut Memory, frames: usize) -> Result<Step> {
        if self.phase == "motion" && self.poses < 30 {
            return Ok(Step::Wait);
        }
        if self.phase == "motion" {
            println!(
                "PASS sampled 10 reactions / {} presents · {}",
                self.poses, m.skin
            );
            self.poses = 0;
        }
        if frames < self.previous + 2 {
            return Ok(Step::Wait);
        }
        self.previous = frames;
        let skin = &m.skin;
        let i = self.index;
        self.index += 1;
        let notes = db.recent()?;
        let n = notes.len();
        ensure!(db.scope == id);
        let token = match id {
            "whale" => "QA-blue",
            "maple" => "QA-autumn",
            _ => "QA-steel",
        };
        ensure!(notes.iter().all(|t| t.text == token), "cross-profile read");
        println!(
            "{} {i} profile={token} skin={skin} notes={n} gpu={frames}",
            self.phase
        );
        let installed = |key: &str| m.installed.iter().any(|a| a.0 == key);
        let op = match (self.phase.as_str(), i) {
            ("install", 0) => {
                ensure!(id == "whale" && skin == W && n == 0);
                db.save("事实", token, None)?;
                Op::Switch("maple".into())
            }
            ("install", 1) => {
                ensure!(id == "maple" && skin == M && n == 0);
                db.save("事实", token, None)?;
                Op::Preview(S.into())
            }
            ("install", 2) => {
                ensure!(skin == S && !installed(S) && n == 1);
                Op::Cancel
            }
            ("install", 3) => {
                ensure!(skin == M && n == 1);
                Op::Preview(S.into())
            }
            ("install", 4) => {
                ensure!(skin == S && m.preview.is_some() && n == 1);
                Op::Install
            }
            ("install", 5) => {
                ensure!(installed(S) && id == "maple" && n == 1);
                Op::Wear(M.into())
            }
            ("install", 6) => {
                ensure!(skin == M && n == 1);
                Op::New(S.into())
            }
            ("install", 7) => {
                ensure!(skin == S && id.starts_with("pet-") && n == 0);
                db.save("事实", token, None)?;
                Op::Switch("whale".into())
            }
            ("install", 8) => {
                ensure!(id == "whale" && n == 1 && skin == W);
                Op::Switch(m.profiles[2].0.clone())
            }
            ("install", 9) => {
                ensure!(id.starts_with("pet-") && n == 1 && skin == S);
                return Ok(Step::Done);
            }
            ("motion", 0) => {
                ensure!(skin == S);
                Op::Switch("whale".into())
            }
            ("motion", 1) => {
                ensure!(skin == W);
                Op::Switch("maple".into())
            }
            ("motion", 2) => {
                ensure!(skin == M);
                Op::Switch(m.profiles[2].0.clone())
            }
            ("motion", 3) => {
                ensure!(skin == S);
                return Ok(Step::Done);
            }
            ("reopen", 0) => {
                ensure!(skin == S && n == 1 && id.starts_with("pet-"));
                Op::Disable(S.into())
            }
            ("reopen", 1) => {
                ensure!(skin.is_empty() && installed(S) && n == 1);
                Op::Enable(S.into())
            }
            ("reopen", 2) => {
                ensure!(skin == S && n == 1);
                Op::Remove(S.into())
            }
            ("reopen", 3) => {
                ensure!(skin.is_empty() && !installed(S) && n == 1);
                Op::Switch("maple".into())
            }
            ("reopen", 4) => {
                ensure!(id == "maple" && skin == M && n == 1);
                Op::Remove(M.into())
            }
            ("reopen", 5) => {
                ensure!(skin.is_empty() && !installed(M) && n == 1);
                Op::Switch("whale".into())
            }
            ("reopen", 6) => {
                ensure!(skin == W && n == 1);
                Op::Remove(W.into())
            }
            ("reopen", 7) => {
                ensure!(skin.is_empty() && m.installed.is_empty() && n == 1);
                return Ok(Step::Done);
            }
            ("restore", 0) => {
                ensure!(m.installed.is_empty() && skin.is_empty() && n == 1);
                Op::Preview(W.into())
            }
            ("restore", 1 | 3 | 5) => Op::Install,
            ("restore", 2) => {
                ensure!(skin == W && n == 1);
                Op::Preview(M.into())
            }
            ("restore", 4) => {
                ensure!(skin == M && n == 1);
                Op::Preview(S.into())
            }
            ("restore", 6) => {
                ensure!(skin == S && id == "whale" && n == 1);
                Op::Wear(W.into())
            }
            ("restore", 7) => Op::Switch(m.profiles[2].0.clone()),
            ("restore", 8) => {
                ensure!(skin == S && id.starts_with("pet-") && n == 1 && m.installed.len() == 3);
                return Ok(Step::Done);
            }
            ("managed", 0) => {
                ensure!(
                    id == "whale"
                        && skin == W
                        && n == 0
                        && m.appearance.as_deref() == Some("servant.hya 1.1.0")
                );
                db.save("事实", token, None)?;
                db.feedback("路线", Some("左侧"), &[])?;
                Op::Wear(M.into())
            }
            ("managed", 1) => {
                ensure!(id == "whale" && skin == M && n == 1 && db.lookup("路线")?.is_some());
                Op::Switch("maple".into())
            }
            ("managed", 2) => {
                ensure!(id == "maple" && skin == M && n == 0 && db.lookup("路线")?.is_none());
                db.save("事实", token, None)?;
                Op::ToggleProvider("servant.hya".into(), false)
            }
            ("managed", 3) => {
                ensure!(
                    id == "maple"
                        && skin.is_empty()
                        && m.appearance.is_none()
                        && n == 1
                        && installed(M)
                        && installed(W)
                );
                ensure!(
                    !m.items()
                        .iter()
                        .any(|(_, op, _)| matches!(op, Op::Wear(_) | Op::New(_)))
                );
                Op::Switch("whale".into())
            }
            ("managed", 4) => {
                ensure!(id == "whale" && skin.is_empty() && n == 1);
                Op::ToggleProvider("servant.hya".into(), true)
            }
            ("managed", 5) => {
                ensure!(id == "whale" && skin == M && m.appearance.is_some());
                Op::Wear(W.into())
            }
            ("managed", 6) => {
                ensure!(id == "whale" && skin == W && n == 1);
                Op::Disable(W.into())
            }
            ("managed", 7) => {
                ensure!(skin.is_empty() && id == "whale" && n == 1);
                Op::Switch("maple".into())
            }
            ("managed", 8) => {
                ensure!(id == "maple" && skin == M && n == 1 && db.lookup("路线")?.is_none());
                Op::Enable(W.into())
            }
            ("managed", 9) => Op::Switch("whale".into()),
            ("managed", 10) => {
                ensure!(id == "whale" && skin == W && n == 1 && db.lookup("路线")?.is_some());
                Op::Remove(M.into())
            }
            ("managed", 11) => {
                ensure!(!installed(M) && installed(W) && skin == W && n == 1);
                Op::Switch("maple".into())
            }
            ("managed", 12) => {
                ensure!(skin.is_empty() && id == "maple" && n == 1 && db.lookup("路线")?.is_none());
                println!("PASS managed parent, child lifecycle and actor isolation");
                return Ok(Step::Done);
            }
            ("appearance", 0..=2) => {
                let expected = if i == 1 { M } else { W };
                ensure!(skin == expected && m.appearance.as_deref() == Some("servant.hya 1.1.0"));
                ensure!(id == if i == 1 { "maple" } else { "whale" });
                println!(
                    "P08 appearance {id} {skin} {}",
                    m.appearance.as_deref().unwrap()
                );
                if i == 2 {
                    return Ok(Step::Done);
                }
                Op::Switch(if i == 0 {
                    "maple".into()
                } else {
                    "whale".into()
                })
            }
            ("safe", 0) => {
                ensure!(skin.is_empty() && m.installed.is_empty());
                return Ok(Step::Done);
            }
            _ => anyhow::bail!("unknown phase"),
        };
        if let Op::Switch(next) = &op {
            ensure!(m.profiles.iter().any(|p| p.0 == *next));
        } else {
            ensure!(
                m.items().iter().any(|v| v.1 == op),
                "menu command missing {op:?}"
            );
        }
        Ok(Step::Send(op))
    }
}

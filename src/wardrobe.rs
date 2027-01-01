//! External HYA packs are data. Preview stays in memory until an atomic commit.
use crate::{
    hya::{Atlas, Clip},
    roles::{Pack, Personality},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    pub proactive: bool,
    pub night: bool,
    pub reduce: bool,
    pub pause_daily: bool,
}
impl Options {
    pub fn quiet(&self, hour: u16) -> bool {
        self.night && !(8..22).contains(&hour)
    }
    pub fn night_now(&self) -> bool {
        let mut local = Default::default();
        unsafe {
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut local);
        }
        self.quiet(local.wHour)
    }
    pub fn amplitude(&self, p: &Personality) -> f32 {
        if self.reduce {
            0.
        } else {
            p.motion.clamp(0., 1.)
        }
    }
    pub fn initiate(&self, p: &Personality, idle_secs: u64, quiet: bool) -> bool {
        self.proactive && !quiet && idle_secs >= p.proactive_seconds
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    role: String,
    name: String,
    atlas: String,
    idle: String,
    wave: String,
    extra: String,
    action: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    anchor: Option<[i32; 2]>,
}
impl Manifest {
    fn validate(&self, role: &str) -> Result<()> {
        ensure!(
            self.role == role && matches!(self.version, 1 | 2),
            "动作包版本或角色不匹配"
        );
        let label = |s: &str| {
            !s.trim().is_empty()
                && s.chars().count() <= 24
                && s.chars().all(|c| c.is_alphanumeric() || " -_".contains(c))
        };
        ensure!(label(&self.name) && label(&self.action), "动作信息无效");
        for f in [&self.atlas, &self.idle, &self.wave, &self.extra] {
            ensure!(leaf(f), "无效素材路径");
        }
        if self.version == 2 {
            ensure!(
                self.author.as_deref().is_some_and(label)
                    && matches!(
                        self.license.as_deref(),
                        Some("personal-preview" | "CC0-1.0" | "CC-BY-4.0" | "proprietary")
                    )
                    && self.anchor == Some([256, 474]),
                "需要作者、授权和脚底锚点"
            );
        } else {
            ensure!(
                self.author.is_none() && self.license.is_none() && self.anchor.is_none(),
                "v1 不支持作者信息"
            );
        }
        Ok(())
    }
}
pub struct Candidate {
    pub name: String,
    pub bytes: [Vec<u8>; 5],
}
fn leaf(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 72
        && !s.starts_with('.')
        && !s.ends_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}
pub(crate) use crate::package_files::{read, regular};
pub fn sources(role: &str) -> Vec<PathBuf> {
    let Ok(exe) = std::env::current_exe() else {
        return vec![];
    };
    let Some(home) = exe.parent() else {
        return vec![];
    };
    let root = home.join("packs");
    let dir = root.join(role);
    if regular(&root, true).is_err() || regular(&dir, true).is_err() {
        return vec![];
    }
    let Ok(list) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut paths: Vec<_> = list
        .flatten()
        .filter(|e| leaf(&e.file_name().to_string_lossy()) && regular(&e.path(), true).is_ok())
        .take(16)
        .map(|e| e.path())
        .collect();
    paths.sort();
    paths
}
impl Candidate {
    pub fn read_at(dir: &Path, role: &str) -> Result<(Self, Pack)> {
        regular(dir, true)?;
        let manifest = read(&dir.join("pack.json"), 8192)?;
        let m: Manifest = serde_json::from_slice(&manifest)?;
        m.validate(role)?;
        let candidate = Self {
            name: if m.version == 2 {
                format!(
                    "{} · {} · {}",
                    m.name,
                    m.author.unwrap(),
                    m.license.unwrap()
                )
            } else {
                m.name
            },
            bytes: [
                manifest,
                read(&dir.join(m.atlas), 8 << 20)?,
                read(&dir.join(m.idle), 1 << 20)?,
                read(&dir.join(m.wave), 1 << 20)?,
                read(&dir.join(m.extra), 1 << 20)?,
            ],
        };
        let pack = candidate.build(role)?;
        Ok((candidate, pack))
    }
    fn build(&self, role: &str) -> Result<Pack> {
        let [json, png, idle, wave, extra] = &self.bytes;
        let m: Manifest = serde_json::from_slice(json)?;
        m.validate(role)?;
        let atlas = Atlas::decode(png)?;
        if m.version == 2 {
            crate::studio::check_atlas(&atlas)?;
        }
        let load = |data: &[u8]| Clip::bound(data, role, &m.atlas);
        let (idle, wave, extra) = (load(idle)?, load(wave)?, load(extra)?);
        ensure!(
            idle.is_loop() && !wave.is_loop() && !extra.is_loop(),
            "需要循环待机及两个单次动作"
        );
        for clip in [&idle, &wave, &extra] {
            clip.validate_external(&atlas)?;
            if m.version == 2 {
                clip.check_seam(&idle)?;
            }
        }
        Ok(Pack {
            character: Pack::character(role)?,
            atlas,
            idle,
            wave,
            extra: Some((m.action, extra)),
        })
    }
    fn checksum(&self) -> u32 {
        let mut crc = crc32fast::Hasher::new();
        for part in &self.bytes {
            crc.update(&(part.len() as u64).to_le_bytes());
            crc.update(part);
        }
        crc.finalize()
    }
}
pub struct Wardrobe {
    pub(crate) db: Connection,
    pub options: Options,
    read_only: bool,
}
impl Wardrobe {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("PRAGMA synchronous=FULL;
          CREATE TABLE IF NOT EXISTS prefs(id INTEGER PRIMARY KEY,proactive INTEGER,night INTEGER,reduce INTEGER);
          INSERT OR IGNORE INTO prefs VALUES(1,0,0,0);
          CREATE TABLE IF NOT EXISTS pack(role TEXT,slot INTEGER,manifest BLOB,atlas BLOB,idle BLOB,wave BLOB,extra BLOB,crc INTEGER,PRIMARY KEY(role,slot));")?;
        let options = db.query_row(
            "SELECT proactive,night,reduce FROM prefs WHERE id=1",
            [],
            |r| {
                Ok(Options {
                    proactive: r.get(0)?,
                    night: r.get(1)?,
                    reduce: r.get(2)?,
                    pause_daily: false,
                })
            },
        )?;
        Ok(Self {
            db,
            options,
            read_only: false,
        })
    }
    pub fn fallback() -> Result<Self> {
        let mut v = Self::open(Path::new(":memory:"))?;
        v.read_only = true;
        Ok(v)
    }
    fn writable(&self) -> Result<()> {
        ensure!(
            !self.read_only,
            "外观库无法打开。当前只能预览，请检查存储后重新启动桌宠。"
        );
        Ok(())
    }
    pub fn configure(&mut self, opt: Options) -> Result<()> {
        self.writable()?;
        self.db.execute(
            "UPDATE prefs SET proactive=?,night=?,reduce=? WHERE id=1",
            params![opt.proactive, opt.night, opt.reduce],
        )?;
        self.options = opt;
        Ok(())
    }
    pub fn stored(&self, role: &str, slot: i32) -> Result<Pack> {
        let (bytes,crc)=self.db.query_row("SELECT manifest,atlas,idle,wave,extra,crc FROM pack WHERE role=? AND slot=? AND length(atlas)<=8388608 AND length(manifest)<=8192 AND length(idle)+length(wave)+length(extra)<=3145728",params![role,slot],|r|Ok(([r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?],r.get::<_,u32>(5)?)))?;
        let c = Candidate {
            name: String::new(),
            bytes,
        };
        ensure!(c.checksum() == crc, "缓存已损坏");
        c.build(role)
    }
    pub fn load(&self, role: &str) -> Result<Pack> {
        self.stored(role, 0)
            .or_else(|_| self.stored(role, 1))
            .or_else(|_| Pack::load(role))
    }
    pub fn apply(&mut self, role: &str, c: &Candidate) -> Result<()> {
        self.writable()?;
        c.build(role)?;
        let keep = self.stored(role, 0).is_ok();
        let tx = self.db.transaction()?;
        if keep {
            tx.execute("DELETE FROM pack WHERE role=? AND slot=1", [role])?;
            tx.execute("UPDATE pack SET slot=1 WHERE role=? AND slot=0", [role])?;
        }
        let [manifest, png, idle, wave, extra] = &c.bytes;
        tx.execute(
            "INSERT OR REPLACE INTO pack VALUES(?,0,?,?,?,?,?,?)",
            params![role, manifest, png, idle, wave, extra, c.checksum()],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn restore(&self, role: &str, previous: bool) -> Result<Pack> {
        self.writable()?;
        let pack = if previous {
            self.stored(role, 1).context("还没有可恢复的上一版")?
        } else {
            Pack::load(role)?
        };
        self.db.execute(
            "DELETE FROM pack WHERE role=? AND slot<=?",
            params![role, if previous { 0 } else { 1 }],
        )?;
        Ok(pack)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skin_is_data_only() -> Result<()> {
        let mut manifest: serde_json::Value =
            serde_json::from_str(include_str!("../packs/whale/bow/pack.json"))?;
        for field in ["permissions", "script", "command", "computer", "memory"] {
            manifest[field] = serde_json::json!("not allowed");
            assert!(serde_json::from_value::<Manifest>(manifest.clone()).is_err());
            manifest.as_object_mut().unwrap().remove(field);
        }
        Ok(())
    }
    #[test]
    fn fallback_cannot_silently_accept_preferences() -> Result<()> {
        let mut store = Wardrobe::fallback()?;
        let mut opt = store.options;
        opt.reduce = true;
        assert!(store.configure(opt).is_err());
        assert!(!store.options.reduce);
        assert!(store.restore("whale", false).is_err());
        assert!(store.load("whale").is_ok());
        Ok(())
    }
    #[test]
    fn last_known_good() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "haiyue-{}-{}",
            std::process::id(),
            crate::memory::now()
        ));
        fs::create_dir(&root)?;
        let path = root.join("state.sqlite");
        for f in ["atlas.png", "idle.hya", "wave.hya"] {
            fs::copy(Path::new("assets").join(f), root.join(f))?;
        }
        for f in ["pack.json", "bow.hya"] {
            fs::copy(Path::new("packs/whale/bow").join(f), root.join(f))?;
        }
        let (v1, preview) = Candidate::read_at(&root, "whale")?;
        assert!(preview.extra.is_some() && Candidate::read_at(&root, "maple").is_err());
        let mut w = Wardrobe::open(&path)?;
        assert!(w.load("whale")?.extra.is_none());
        w.apply("whale", &v1)?;
        let mut v2 = v1;
        v2.bytes[0] = String::from_utf8(v2.bytes[0].clone())?
            .replace("鞠躬致意", "问好")
            .into_bytes();
        w.apply("whale", &v2)?;
        assert_eq!(w.load("whale")?.extra.unwrap().0, "问好");
        // Force rollback on connection close, at the interruption point between writes.
        w.db.execute_batch("BEGIN IMMEDIATE; DELETE FROM pack")?;
        drop(w);
        let w = Wardrobe::open(&path)?;
        assert_eq!(w.load("whale")?.extra.unwrap().0, "问好");
        w.db.execute_batch("UPDATE pack SET extra=x'0000' WHERE slot=0")?;
        assert_eq!(w.load("whale")?.extra.unwrap().0, "鞠躬致意");
        assert!(w.restore("whale", true)?.extra.is_some());
        fs::write(root.join("idle.hya"), b"invalid")?;
        assert!(Candidate::read_at(&root, "whale").is_err());
        fs::remove_file(root.join("wave.hya"))?;
        assert!(Candidate::read_at(&root, "whale").is_err());
        assert!(w.load("whale")?.extra.is_some());
        w.db.execute_batch("UPDATE pack SET atlas=x'00'")?;
        assert!(w.load("whale")?.extra.is_none());
        assert!(w.restore("whale", false)?.extra.is_none());
        assert!(!leaf("../bad") && !leaf("C:drive"));
        drop(w);
        for f in fs::read_dir(&root)? {
            fs::remove_file(f?.path())?;
        }
        fs::remove_dir(root)?;
        Ok(())
    }
    #[test]
    fn schedule_and_priority() -> Result<()> {
        let a = Pack::character("whale")?.personality;
        let b = Pack::character("maple")?.personality;
        let mut db = Wardrobe::open(Path::new(":memory:"))?;
        let mut opt = db.options;
        assert!(!opt.initiate(&a, 3600, false));
        opt.proactive = true;
        opt.night = true;
        assert!([22, 23, 0, 7].into_iter().all(|h| opt.quiet(h)));
        assert!(!opt.quiet(8) && !opt.quiet(21));
        assert!(
            opt.initiate(&a, 910, false)
                && !opt.initiate(&b, 910, false)
                && !opt.initiate(&a, 910, true)
        );
        assert!(opt.amplitude(&a) > opt.amplitude(&b));
        opt.reduce = true;
        db.configure(opt)?;
        assert_eq!(db.options.amplitude(&a), 0.);
        Ok(())
    }
}

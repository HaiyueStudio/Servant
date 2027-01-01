//! Data-only avatars. Neither the visual binding nor the package selects a memory scope.
use crate::{
    daily::{Action, Library, SEMANTICS},
    hya::{Atlas, Clip},
    roles::{Character, Pack},
    wardrobe::{read, regular},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    avatar_format: u32,
    id: String,
    version: String,
    name: String,
    author: String,
    license: String,
    profile: String,
    anchors: Anchors,
    pages: BTreeMap<String, Page>,
    clips: BTreeMap<String, Track>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchors {
    head: [f32; 2],
    feet: [f32; 2],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    image: String,
    binding: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    page: String,
    file: String,
    layout: Option<String>,
}

fn identifier(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.split('.').all(|v| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
        })
}
fn valid_file(s: &str, ext: &str) -> bool {
    identifier(s)
        && s.ends_with(ext)
        && !matches!(
            s.split('.').next(),
            Some("nul" | "con" | "prn" | "aux" | "com1" | "lpt1")
        )
}
fn label(s: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= 32
        && s.chars()
            .all(|x| x.is_alphanumeric() || " .·_-".contains(x))
}
const LIMIT: usize = 64 << 20;
impl Manifest {
    fn parse(raw: &[u8]) -> Result<Self> {
        ensure!(raw.len() <= 32768);
        let m: Self = serde_json::from_slice(raw)?;
        ensure!(
            m.avatar_format == 1
                && m.profile == "hya1-v3-sprite-512"
                && identifier(&m.id)
                && label(&m.name)
                && label(&m.author)
                && matches!(
                    m.license.as_str(),
                    "personal-preview" | "CC0-1.0" | "CC-BY-4.0" | "proprietary"
                ),
            "形象标识或许可错误"
        );
        ensure!(
            m.version.split('.').count() == 3
                && m.version
                    .split('.')
                    .all(|v| v.parse::<u16>().is_ok_and(|x| x.to_string() == v))
        );
        ensure!(
            m.anchors
                .head
                .into_iter()
                .chain(m.anchors.feet)
                .all(|v| (0.0..=1.).contains(&v))
                && m.anchors.head[1] < m.anchors.feet[1]
        );
        ensure!(
            (1..=16).contains(&m.pages.len())
                && m.clips.contains_key("idle")
                && m.clips.contains_key("wave")
        );
        for (k, p) in &m.pages {
            ensure!(identifier(k) && identifier(&p.binding) && valid_file(&p.image, ".png"));
        }
        for (k, t) in &m.clips {
            ensure!(
                matches!(k.as_str(), "idle" | "wave") || SEMANTICS.iter().any(|(_, v)| v == k),
                "未知动作"
            );
            ensure!(valid_file(&t.file, ".hya") && m.pages.contains_key(&t.page));
            if let Some(l) = &t.layout {
                ensure!(
                    l == "gesture-v1"
                        && matches!(
                            k.as_str(),
                            "ponder"
                                | "blast"
                                | "run"
                                | "lift"
                                | "carry"
                                | "toss"
                                | "clap"
                                | "ready"
                                | "sad"
                                | "tap"
                        )
                );
            }
        }
        ensure!(
            m.clips["idle"].page == m.clips["wave"].page,
            "基础动作必须同页"
        );
        Ok(m)
    }
    fn names(&self) -> BTreeSet<&str> {
        std::iter::once("avatar.json")
            .chain(self.pages.values().map(|p| p.image.as_str()))
            .chain(self.clips.values().map(|c| c.file.as_str()))
            .collect()
    }
}
pub struct Bundle {
    pub id: String,
    pub name: String,
    pub version: String,
    pub data: Vec<u8>,
}
impl Bundle {
    pub fn read_at(dir: &Path) -> Result<Self> {
        regular(dir, true)?;
        let raw = read(&dir.join("avatar.json"), 32768)?;
        let m = Manifest::parse(&raw)?;
        ensure!(
            dir.file_name().and_then(|s| s.to_str()) == Some(m.id.as_str()),
            "目录必须与形象 ID 一致"
        );
        let files = m.names();
        let mut count = 0;
        for entry in std::fs::read_dir(dir)? {
            let e = entry?;
            ensure!(
                files.contains(e.file_name().to_str().context("非法文件名")?),
                "形象包包含清单外文件"
            );
            count += 1;
        }
        ensure!(count == files.len());
        let mut data = vec![];
        // Length-prefixed, lexically ordered. Store exactly the bytes that were previewed.
        for name in
            std::iter::once("avatar.json").chain(files.into_iter().filter(|n| *n != "avatar.json"))
        {
            let b = if name == "avatar.json" {
                raw.clone()
            } else {
                read(
                    &dir.join(name),
                    if name.ends_with(".png") {
                        8 << 20
                    } else {
                        1 << 20
                    },
                )?
            };
            ensure!(data.len() + b.len() + 4 <= LIMIT);
            data.extend_from_slice(&(b.len() as u32).to_le_bytes());
            data.extend_from_slice(&b);
        }
        Ok(Self {
            id: m.id,
            name: m.name,
            version: m.version,
            data,
        })
    }
    pub fn digest(&self) -> String {
        format!("{:x}", Sha256::digest(&self.data))
    }
    pub fn decode(&self, character: Character) -> Result<(Pack, Library)> {
        let mut bytes = self.data.as_slice();
        fn take<'a>(data: &mut &'a [u8], limit: usize) -> Result<&'a [u8]> {
            let n =
                u32::from_le_bytes(data.split_off(..4).context("缺失长度")?.try_into()?) as usize;
            ensure!((1..=limit).contains(&n));
            data.split_off(..n).context("文件被截断")
        }
        let m = Manifest::parse(take(&mut bytes, 32768)?)?;
        ensure!(
            self.id == m.id
                && self.name == m.name
                && self.version == m.version
                && self.data.len() <= LIMIT
        );
        let mut files = BTreeMap::new();
        for name in m.names().into_iter().filter(|n| *n != "avatar.json") {
            files.insert(
                name,
                take(
                    &mut bytes,
                    if name.ends_with(".png") {
                        8 << 20
                    } else {
                        1 << 20
                    },
                )?,
            );
        }
        ensure!(bytes.is_empty());
        let mut lib = Library {
            head: m.anchors.head,
            ..Library::default()
        };
        let base = &m.clips["idle"].page;
        let mut pages = BTreeMap::new();
        for (k, page) in &m.pages {
            if k != base {
                pages.insert(k, lib.sheets.len());
                lib.sheets.push(Atlas::decode(files[page.image.as_str()])?);
            }
        }
        let atlas = Atlas::decode(files[m.pages[base].image.as_str()])?;
        let load = |k: &str| -> Result<Clip> {
            let t = &m.clips[k];
            let p = &m.pages[&t.page];
            let c = Clip::bound(files[t.file.as_str()], &p.binding, &p.image)?;
            c.validate_avatar()?;
            Ok(c)
        };
        let idle = load("idle")?;
        let wave = load("wave")?;
        ensure!(idle.is_loop() && !wave.is_loop());
        for c in [&idle, &wave] {
            c.validate_external(&atlas)?;
        }
        let pack = Pack {
            character,
            atlas,
            idle,
            wave,
            extra: None,
        };
        for (kind, name) in SEMANTICS {
            let (clip, sheet, legacy) = if let Some(t) = m.clips.get(name) {
                lib.declared.push(name);
                let sheet = pages.get(&t.page).copied().unwrap_or(usize::MAX);
                let c = load(name)?;
                let img = lib.sheets.get(sheet).unwrap_or(&pack.atlas);
                if t.layout.is_none() {
                    c.validate_visible(img)?;
                } else {
                    ensure!(img.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 20));
                }
                (c, sheet, t.layout.is_some())
            } else {
                (fallback(&pack, kind), usize::MAX, false)
            };
            lib.clips.push((kind, clip));
            lib.actions.push((kind, sheet, legacy));
        }
        Ok((pack, lib))
    }
}
fn fallback(pack: &Pack, k: Action) -> Clip {
    if matches!(
        k,
        Action::Win | Action::Praise | Action::Pat | Action::Clap | Action::Play
    ) {
        pack.wave.clone()
    } else {
        pack.idle.clone()
    }
}
pub fn basic(pack: &Pack) -> Library {
    let mut lib = Library {
        head: [0.5, 0.225],
        ..Library::default()
    };
    for (kind, _) in SEMANTICS {
        lib.clips.push((kind, fallback(pack, kind)));
        lib.actions.push((kind, usize::MAX, false));
    }
    lib
}
pub fn sources(root: &Path) -> Vec<String> {
    if regular(root, true).is_err() {
        return vec![];
    }
    let Ok(dir) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut ids: Vec<_> = dir
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().into_string().ok()?;
            (identifier(&id)
                && regular(&e.path(), true).is_ok()
                && regular(&e.path().join("avatar.json"), false).is_ok())
            .then_some(id)
        })
        .take(32)
        .collect();
    ids.sort();
    ids
}

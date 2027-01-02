//! A minimal installable work.feed provider. No vendor dispatch for unprivileged feeds.
use crate::wardrobe::regular;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    min: u32,
    max: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Service {
    name: String,
    major: u32,
    method: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    manifest_version: u32,
    id: String,
    version: String,
    target: String,
    entry: String,
    args: Vec<String>,
    protocol: Version,
    provides: Vec<Service>,
    requires: Vec<Value>,
    permissions: Vec<String>,
    activation: String,
    state_schema: u32,
    #[serde(default, rename = "snapshot_pages")]
    _pages: bool,
    #[serde(default)]
    collector_input: bool,
}
pub struct Package {
    pub id: String,
    pub digest: String,
    pub m: Value,
    pub dir: PathBuf,
    bytes: Vec<u8>,
    manifest: Vec<u8>,
    entry: String,
    _locks: [File; 2],
}
fn locked(p: &Path, max: u64) -> Result<(File, Vec<u8>)> {
    regular(p, false)?;
    let f = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(p)?;
    let mut v = Vec::new();
    (&f).take(max + 1).read_to_end(&mut v)?;
    ensure!((1..=max).contains(&(v.len() as u64)));
    Ok((f, v))
}
pub fn valid_id(id: &str) -> bool {
    (3..=64).contains(&id.len())
        && id.contains('.')
        && id.split('.').all(|p| {
            p.starts_with(|c: char| c.is_ascii_lowercase())
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !matches!(p, "con" | "prn" | "aux" | "nul")
                && !p.starts_with("com1")
                && !p.starts_with("lpt1")
        })
}
impl Package {
    pub fn inspect(dir: &Path) -> Result<Self> {
        regular(dir, true)?;
        ensure!(
            fs::read_dir(dir)?.count() == 2,
            "来源包应只包含 plugin.json 和一个 exe"
        );
        let (a, manifest) = locked(&dir.join("plugin.json"), 16384)?;
        let v: Manifest = serde_json::from_slice(&manifest)?;
        ensure!(
            v.manifest_version == 1
                && v.target == "x86_64-pc-windows-msvc"
                && v.protocol.min == 1
                && v.protocol.max >= 1
                && v.activation == "on_demand"
                && v.state_schema == 1
                && v.args == ["--stdio"]
                && v.requires.is_empty()
                && !(v.collector_input && (v._pages || !v.permissions.is_empty())),
            "协议、平台或依赖不兼容"
        );
        ensure!(
            valid_id(&v.id)
                && v.version.len() < 32
                && v.version.split('.').count() == 3
                && v.version.split('.').all(|x| x.parse::<u32>().is_ok())
        );
        ensure!(
            v.entry.len() <= 80
                && v.entry.ends_with(".exe")
                && v.entry[..v.entry.len() - 4]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                && v.entry.len() > 4
        );
        ensure!(
            v.provides.len() == 1
                && v.provides[0].name == "work.feed"
                && v.provides[0].major == 1
                && v.provides[0].method == "feed.poll",
            "需要 work.feed/v1"
        );
        let (b, bytes) = locked(&dir.join(&v.entry), 64 << 20)?;
        ensure!(bytes.starts_with(b"MZ"));
        let sha = format!("{:x}", Sha256::digest(&bytes));
        match v.id.as_str() {
            "source.codex" | "source.studio" => {
                let tag = v.id.trim_start_matches("source.");
                ensure!(
                    v.permissions == [format!("{tag}.progress.read")]
                        && v.entry == format!("source-{tag}.exe")
                        && include_str!("feed-pins.txt")
                            .lines()
                            .any(|l| l.trim() == format!("{} {sha}", v.id)),
                    "特权来源未通过宿主固定指纹校验"
                );
            }
            _ => ensure!(
                v.permissions.is_empty() && !v.id.starts_with("haiyue."),
                "第三方来源不能申请宿主权限或冒用内置 ID"
            ),
        }
        let digest = format!(
            "{:x}",
            Sha256::new()
                .chain_update(Sha256::digest(&manifest))
                .chain_update(sha)
                .finalize()
        );
        Ok(Self {
            id: v.id,
            entry: v.entry,
            digest,
            m: serde_json::from_slice(&manifest)?,
            dir: dir.to_owned(),
            bytes,
            manifest,
            _locks: [a, b],
        })
    }
    pub fn stage(&self, dir: &Path) -> Result<()> {
        fs::create_dir(dir)?;
        for (name, data) in [("plugin.json", &self.manifest), (&*self.entry, &self.bytes)] {
            let mut f = File::create_new(dir.join(name))?;
            f.write_all(data)?;
            f.sync_all()?;
        }
        ensure!(Self::inspect(dir)?.digest == self.digest);
        Ok(())
    }
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(self.dir.join(&self.entry));
        cmd.current_dir(&self.dir).env_clear();
        for k in ["SystemRoot", "WINDIR", "COMPUTERNAME"] {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        cmd
    }
}
pub fn dir(base: &Path, digest: &str) -> Result<PathBuf> {
    ensure!(digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()));
    Ok(base.join(digest))
}
pub fn installed(db: &Path, id: &str, digest: &str) -> Result<Package> {
    let p = Package::inspect(&dir(db.parent().context("无来源目录")?, digest)?).map_err(|e| {
        if e.is::<std::io::Error>() {
            e
        } else {
            e.context(crate::bridge::Fault::Protocol("来源包无法通过验证"))
        }
    })?;
    ensure!(
        p.id == id && p.digest == digest,
        crate::bridge::Fault::Protocol("来源包与确认时不一致")
    );
    Ok(p)
}

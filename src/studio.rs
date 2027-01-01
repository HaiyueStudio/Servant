//! HYA templates are encoded by tools/moods.mjs. Runtime only assembles
//! approved tiles and data; no script, command or capability comes from a pack.
use crate::{
    hya::Atlas,
    wardrobe::{self, Candidate},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Cursor,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[cfg(test)]
const BASE: &[u8] = include_bytes!("../assets/atlas.png");
fn original_reference() -> Result<Vec<u8>> {
    #[cfg(test)]
    {
        Ok(BASE.to_vec())
    }
    #[cfg(not(test))]
    {
        use sha2::{Digest, Sha256};
        let root = std::env::current_exe()?
            .parent()
            .context("exe")?
            .join("avatars")
            .join("haiyue.whale");
        let data =
            wardrobe::read(&root.join("atlas.png"), 8 << 20).context("未找到小鲸原始参考图")?;
        ensure!(
            format!("{:X}", Sha256::digest(&data))
                == "13D12FA2DF78D9662F642D4E7A924A7437AF39A02D2CD4B7FE3857F89171C584",
            "参考图已更换，停止生成"
        );
        Ok(data)
    }
}
pub const MOODS: [(&str, &str, &[u8]); 3] = [
    ("shy", "害羞", include_bytes!("../authoring/hya/shy.hya")),
    (
        "sleepy",
        "困倦",
        include_bytes!("../authoring/hya/sleepy.hya"),
    ),
    (
        "cheer",
        "庆祝",
        include_bytes!("../authoring/hya/cheer.hya"),
    ),
];
const IDLE: &[u8] = include_bytes!("../authoring/hya/idle.hya");
const WAVE: &[u8] = include_bytes!("../authoring/hya/wave.hya");
const PROMPT: &str = include_str!("../authoring/prompt.txt");
fn offset(tile: usize, x: usize, y: usize) -> usize {
    4 * ((tile / 3 * 512 + y) * 1536 + tile % 3 * 512 + x)
}
pub fn check_atlas(a: &Atlas) -> Result<()> {
    let mut prints = std::collections::HashSet::new();
    for i in 0..6 {
        let mut floor = 0;
        let mut feet = (512, 0);
        let mut pixels = 0;
        let mut crc = crc32fast::Hasher::new();
        for y in 0..512 {
            let start = offset(i, 0, y);
            let row = &a.rgba[start..start + 2048];
            crc.update(row);
            for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
                if p[3] > 20 {
                    ensure!(
                        (3..509).contains(&x) && (3..509).contains(&y),
                        "第 {} 帧透明边缘不足",
                        i + 1
                    );
                }
                if p[3] > 128 {
                    floor = y;
                    pixels += 1;
                    if y >= 459 {
                        feet = (feet.0.min(x), feet.1.max(x));
                    }
                }
            }
        }
        ensure!(
            (468..=480).contains(&floor) && (243..=269).contains(&((feet.0 + feet.1) / 2)),
            "第 {} 帧脚底位置错误 y={} x={:?}",
            i + 1,
            floor,
            feet
        );
        ensure!(
            (45000..=180000).contains(&pixels) && prints.insert(crc.finalize()),
            "第 {} 帧轮廓异常或重复",
            i + 1
        );
    }
    Ok(())
}
fn raw(bytes: &[u8]) -> Result<Vec<u8>> {
    let atlas = Atlas::decode(bytes)?;
    check_atlas(&atlas)?;
    let mut decoder = png::Decoder::new(Cursor::new(bytes)).read_info()?;
    let mut data = vec![0; atlas.rgba.len()];
    decoder.next_frame(&mut data)?;
    Ok(data)
}
fn sheet(base: &[u8], generated: &[u8], idx: usize) -> Result<Vec<u8>> {
    let mut pixels = vec![0; 1536 * 1024 * 4];
    for (to, (src, from)) in [
        (base, 0),
        (base, 2),
        (base, 3),
        (base, 4),
        (generated, idx * 2),
        (generated, idx * 2 + 1),
    ]
    .into_iter()
    .enumerate()
    {
        for y in 0..512 {
            let a = offset(from, 0, y);
            let b = offset(to, 0, y);
            pixels[b..b + 2048].copy_from_slice(&src[a..a + 2048]);
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 1536, 1024);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header()?;
        w.write_image_data(&pixels)?;
        w.finish()?;
    }
    Ok(out)
}
pub fn make(input: &Path, output: &Path) -> Result<()> {
    let src = raw(&wardrobe::read(input, 8 << 20)?)?;
    let base = raw(&original_reference()?)?;
    fs::create_dir(output)?;
    for (idx, (name, label, hya)) in MOODS.iter().enumerate() {
        let folder = output.join(name);
        fs::create_dir(&folder)?;
        let json = serde_json::json!({"version":2,"name":label,"action":label,"role":"whale","author":"海月 AI 辅助","license":"personal-preview","anchor":[256,474],
            "atlas":"atlas.png","idle":"idle.hya","wave":"wave.hya","extra":"extra.hya"});
        fs::write(folder.join("atlas.png"), sheet(&base, &src, idx)?)?;
        for (file, data) in [("idle.hya", IDLE), ("wave.hya", WAVE), ("extra.hya", *hya)] {
            fs::write(folder.join(file), data)?;
        }
        fs::write(folder.join("pack.json"), serde_json::to_vec_pretty(&json)?)?;
        verify(&folder, "whale")?;
    }
    Ok(())
}
pub fn verify(folder: &Path, role: &str) -> Result<()> {
    let (c, p) = Candidate::read_at(folder, role)?;
    let (name, clip) = p.extra.context("action")?;
    println!("validated {} / {name} {:.2}s", c.name, clip.duration);
    Ok(())
}
fn root() -> Result<PathBuf> {
    Ok(crate::pipe::home()?.join("studio"))
}
pub fn generated() -> Vec<PathBuf> {
    let Ok(root) = root() else { return vec![] };
    if wardrobe::regular(&root, true).is_err() {
        return vec![];
    }
    let Ok(entries) = fs::read_dir(&root) else {
        return vec![];
    };
    let Some(last) = entries
        .flatten()
        .filter(|e| {
            let s = e.file_name();
            let s = s.to_string_lossy();
            s.starts_with("set-")
                && s[4..].bytes().all(|x| x.is_ascii_digit())
                && wardrobe::regular(&e.path(), true).is_ok()
        })
        .map(|e| e.path())
        .max()
    else {
        return vec![];
    };
    MOODS.iter().map(|(n, _, _)| last.join(n)).collect()
}
// Stop the direct child even when a modal Win32 message loop suspends poll().
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
struct Deadline {
    cancel: std::sync::mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<Result<std::process::ExitStatus>>>,
}
impl Deadline {
    fn new(child: Child, limit: Duration) -> Result<Self> {
        let mut guard = ChildGuard(child);
        let deadline = Instant::now() + limit;
        let (cancel, commands) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("pet-image-deadline".into())
            .spawn(move || {
                // Keep the RAII wrapper intact across thread spawn failure.
                let child = &mut guard;
                loop {
                    if let Some(status) = child.0.try_wait()? {
                        return Ok(status);
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    ensure!(!left.is_zero(), "图像任务超时");
                    match commands.recv_timeout(left.min(Duration::from_millis(50))) {
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        _ => anyhow::bail!("已取消图像任务"),
                    }
                }
            })?;
        Ok(Self {
            cancel,
            worker: Some(worker),
        })
    }
    fn poll(&mut self) -> Result<Option<std::process::ExitStatus>> {
        if !self
            .worker
            .as_ref()
            .context("图像任务已结束")?
            .is_finished()
        {
            return Ok(None);
        }
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("图像工具监控异常"))?
            .map(Some)
    }
}
impl Drop for Deadline {
    fn drop(&mut self) {
        let _ = self.cancel.send(());
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
struct RequestFolder(PathBuf);
impl Drop for RequestFolder {
    fn drop(&mut self) {
        let dir = &self.0;
        if wardrobe::regular(dir, true).is_err() {
            return;
        }
        for name in ["reference.png", "answer.txt"] {
            let _ = fs::remove_file(dir.join(name));
        }
        let packs = dir.join("packs");
        if wardrobe::regular(&packs, true).is_ok() {
            for (name, _, _) in MOODS {
                let folder = packs.join(name);
                if wardrobe::regular(&folder, true).is_err() {
                    continue;
                }
                for file in [
                    "atlas.png",
                    "idle.hya",
                    "wave.hya",
                    "extra.hya",
                    "pack.json",
                ] {
                    let _ = fs::remove_file(folder.join(file));
                }
                let _ = fs::remove_dir(folder);
            }
            let _ = fs::remove_dir(packs);
        }
        let _ = fs::remove_dir(dir);
    }
}
pub struct Job {
    child: Deadline,
    dir: RequestFolder,
    time: SystemTime,
    tag: String,
}
impl Job {
    pub fn start() -> Result<Self> {
        let exe = crate::conversation::executable()?;
        let dir = root()?;
        fs::create_dir_all(&dir)?;
        wardrobe::regular(&dir, true)?;
        let time = SystemTime::now();
        let tag = time.duration_since(UNIX_EPOCH)?.as_millis().to_string();
        let dir = dir.join(format!("request-{tag}"));
        fs::create_dir(&dir)?;
        let folder = RequestFolder(dir.clone());
        let image = dir.join("reference.png");
        fs::write(&image, original_reference()?)?;
        let child = Command::new(exe)
            .current_dir(&dir)
            .creation_flags(0x08000000)
            .args([
                "exec",
                "--ephemeral",
                "--ignore-user-config",
                "--no-subagents",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "-o",
            ])
            .arg(dir.join("answer.txt"))
            .arg("--image")
            .arg(image)
            .arg("--")
            .arg(PROMPT)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            child: Deadline::new(child, Duration::from_secs(360))?,
            dir: folder,
            time,
            tag,
        })
    }
    pub fn poll(&mut self) -> Result<bool> {
        let Some(status) = self.child.poll()? else {
            return Ok(false);
        };
        ensure!(
            status.success(),
            "Codex 图像工具未完成任务，请检查登录与可用额度"
        );
        let answer = String::from_utf8(wardrobe::read(&self.dir.0.join("answer.txt"), 2048)?)?;
        let path = Path::new(answer.trim().trim_matches('"'));
        let home = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".codex")))
            .context("Codex")?;
        let image = validated_output(path, &home.join("generated_images"), self.time)?;
        let path = self.dir.0.join("packs");
        make(&image, &path)?;
        fs::rename(path, root()?.join(format!("set-{}", self.tag)))?;
        Ok(true)
    }
}
fn validated_output(path: &Path, images: &Path, time: SystemTime) -> Result<PathBuf> {
    let rel = path.strip_prefix(images)?;
    let parts: Vec<_> = rel.components().collect();
    ensure!(parts.len() == 2 && path.extension().is_some_and(|x| x == "png"));
    for part in parts {
        let std::path::Component::Normal(s) = part else {
            anyhow::bail!("非法路径")
        };
        ensure!(s.to_str().is_some_and(|n| {
            !n.starts_with('.')
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }));
    }
    wardrobe::regular(images, true)?;
    wardrobe::regular(path.parent().context("image parent")?, true)?;
    wardrobe::regular(path, false)?;
    ensure!(fs::metadata(path)?.modified()? >= time, "拒绝旧的图像结果");
    Ok(path.to_owned())
}
pub fn title(path: &Path) -> String {
    let n = path.file_name().unwrap_or_default().to_string_lossy();
    let fresh = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.starts_with("set-"));
    let label = MOODS.iter().find(|m| m.0 == n).map(|m| m.1).unwrap_or(&n);
    format!("{}{}", if fresh { "新生成 · " } else { "" }, label)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use crate::wardrobe::Wardrobe;
    use serde_json::Value;
    fn pair(a: &Path, b: &Path, role: &str, independent: bool) -> Result<()> {
        let (one, _) = Candidate::read_at(a, role)?;
        let (two, _) = Candidate::read_at(b, role)?;
        let author = |c: &Candidate| -> Result<String> {
            let meta: Value = serde_json::from_slice(&c.bytes[0])?;
            Ok(meta["author"].as_str().context("作者声明")?.to_lowercase())
        };
        if independent {
            ensure!(author(&one)? != author(&two)?, "需要两份独立作者声明");
        }
        ensure!(one.bytes[1] != two.bytes[1], "图集须有区别");
        let path = std::env::temp_dir().join(format!(
            "pet-wardrobe-{}-{independent}.sqlite",
            std::process::id()
        ));
        let mut db = Wardrobe::open(&path)?;
        let mut memory = Memory::open(Path::new(":memory:"), role)?;
        memory.enable(true)?;
        memory.save("偏好", "小鲸测试记录", None)?;
        let options = db.options;
        db.apply(role, &one)?;
        let first = db.load(role)?.atlas.rgba;
        db.apply(role, &two)?;
        drop(db);
        let db = Wardrobe::open(&path)?;
        assert_ne!(db.load(role)?.atlas.rgba, first);
        assert_eq!(db.restore(role, true)?.atlas.rgba, first);
        assert_eq!(db.load(role)?.atlas.rgba, first);
        ensure!(
            memory.enabled()?
                && memory.recent()?[0].text == "小鲸测试记录"
                && db.options == options
        );
        drop(db);
        fs::remove_file(path)?;
        Ok(())
    }
    #[test]
    #[ignore = "requires two independently authored v2 packs for the same role"]
    fn independent_creators() -> Result<()> {
        pair(
            Path::new(&std::env::var("PET_AUTHOR_A")?),
            Path::new(&std::env::var("PET_AUTHOR_B")?),
            &std::env::var("PET_AUTHOR_ROLE")?,
            true,
        )
    }
    #[test]
    fn generated_data_seam_author_and_rollback() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("pet-art-{}", std::process::id()));
        let source = Path::new("authoring/whale-moods.png");
        make(source, &dir)?;
        let a = dir.join("shy");
        let b = dir.join("cheer");
        pair(&a, &b, "whale", false)?;
        assert!(pair(&a, &b, "whale", true).is_err());
        let mut meta: Value = serde_json::from_slice(&fs::read(a.join("pack.json"))?)?;
        for (key, value) in [
            ("author", ""),
            ("license", "unverified"),
            ("script", "not-allowed"),
            ("atlas", "../atlas.png"),
        ] {
            let old = meta.clone();
            meta[key] = value.into();
            fs::write(a.join("pack.json"), serde_json::to_vec(&meta)?)?;
            assert!(Candidate::read_at(&a, "whale").is_err());
            meta = old;
        }
        let mut atlas = Atlas::decode(BASE)?;
        atlas.rgba[3] = 255;
        assert!(check_atlas(&atlas).is_err());
        let path = a.join("atlas.png");
        assert!(validated_output(&path, &dir, SystemTime::now() + Duration::from_secs(1)).is_err());
        assert!(validated_output(&path, &dir, UNIX_EPOCH).is_ok());
        assert!(validated_output(source, &dir, UNIX_EPOCH).is_err());
        for (name, _, _) in MOODS {
            let p = dir.join(name);
            for file in [
                "atlas.png",
                "pack.json",
                "idle.hya",
                "extra.hya",
                "wave.hya",
            ] {
                fs::remove_file(p.join(file))?;
            }
            fs::remove_dir(p)?;
        }
        fs::remove_dir(dir)?;
        Ok(())
    }
}

#[cfg(test)]
mod delivery {
    use super::*;
    // The producer is simulated. Exercise the real freshness, path, atomic
    // publish, cancellation and discovery code against the generated PNG.
    #[test]
    fn sleeping_worker() -> Result<()> {
        if let Some(dir) = std::env::var_os("PET_SLEEPING_WORKER") {
            let dir = PathBuf::from(dir);
            let scratch = PathBuf::from(std::env::var_os("PET_TEST_CHILD_DIR").context("scratch")?);
            ensure!(
                scratch
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("pet-outbox-")
                    && dir.starts_with(&scratch)
                    && dir == root()?.join("request-test")
            );
            let _marker = fs::File::create_new(dir.join("running"))?;
            std::thread::sleep(Duration::from_secs(30));
        }
        Ok(())
    }
    #[test]
    fn result_and_cancel() -> Result<()> {
        if std::env::var_os("PET_TEST_CHILD_DIR").is_none() {
            let scratch = std::env::temp_dir().join(format!(
                "pet-outbox-{}-{}",
                std::process::id(),
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
            ));
            fs::create_dir(&scratch)?;
            let result = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "studio::delivery::result_and_cancel",
                    "--nocapture",
                ])
                .env("PET_TEST_CHILD_DIR", &scratch)
                .env("LOCALAPPDATA", &scratch)
                .env("CODEX_HOME", &scratch)
                .status()?;
            ensure!(result.success());
            fs::remove_dir(scratch)?;
            return Ok(());
        }
        let scratch = PathBuf::from(std::env::var_os("PET_TEST_CHILD_DIR").unwrap());
        ensure!(
            scratch.parent() == Some(std::env::temp_dir().as_path())
                && scratch
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("pet-outbox-")
        );
        ensure!(root()?.starts_with(&scratch) && fs::read_dir(&scratch)?.next().is_none());
        let source = scratch.join("generated_images").join("test");
        fs::create_dir_all(&source)?;
        let png = source.join("tile.png");
        fs::copy("authoring/whale-moods.png", &png)?;
        let inbox = root()?.join("request-test");
        let prepare = |slow: bool, timeout: u64| -> Result<Job> {
            fs::create_dir_all(&inbox)?;
            fs::write(inbox.join("answer.txt"), png.to_string_lossy().as_bytes())?;
            let mut command = Command::new(std::env::current_exe()?);
            if slow {
                command
                    .args(["--exact", "studio::delivery::sleeping_worker"])
                    .env("PET_SLEEPING_WORKER", &inbox);
            } else {
                command.arg("--list");
            }
            let child = command.stdout(Stdio::null()).spawn()?;
            let job = Job {
                child: Deadline::new(child, Duration::from_millis(timeout))?,
                dir: RequestFolder(inbox.clone()),
                time: UNIX_EPOCH,
                tag: "123".into(),
            };
            if slow {
                for _ in 0..300 {
                    if inbox.join("running").exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                ensure!(inbox.join("running").exists());
                fs::remove_file(inbox.join("running"))?;
            }
            Ok(job)
        };
        let cancelled = prepare(true, 30000)?;
        assert!(!cancelled.child.worker.as_ref().unwrap().is_finished());
        drop(cancelled);
        ensure!(generated().is_empty() && !inbox.exists());
        let mut expired = prepare(true, 1200)?;
        // No UI polling while the child runs past its deadline.
        std::thread::sleep(Duration::from_millis(1450));
        ensure!(expired.child.worker.as_ref().unwrap().is_finished());
        ensure!(expired.poll().unwrap_err().to_string().contains("超时"));
        fs::create_dir_all(inbox.join("packs/shy"))?;
        fs::write(inbox.join("packs/shy/atlas.png"), b"partial")?;
        drop(expired);
        ensure!(generated().is_empty() && !inbox.exists());
        let mut completed = prepare(false, 15000)?;
        while !completed.poll()? {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(completed);
        let paths = generated();
        assert_eq!(paths.len(), 3);
        for folder in paths {
            ensure!(folder.starts_with(&scratch));
            verify(&folder, "whale")?;
            for file in [
                "atlas.png",
                "pack.json",
                "idle.hya",
                "extra.hya",
                "wave.hya",
            ] {
                fs::remove_file(folder.join(file))?;
            }
            fs::remove_dir(folder)?;
        }
        fs::remove_dir(root()?.join("set-123"))?;
        fs::remove_dir(root()?)?;
        fs::remove_dir(scratch.join("HaiyuePet"))?;
        fs::remove_file(png)?;
        fs::remove_dir(source)?;
        fs::remove_dir(scratch.join("generated_images"))?;
        Ok(())
    }
}

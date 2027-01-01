//! Only a single integer crosses each direction of the WASM boundary.
//! No WASI, host callbacks or guest-selected resources are linked.
use crate::wardrobe::{read, regular};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};

const MAX: usize = 32768;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    abi: u8,
    id: String,
    version: u32,
    module: String,
    permission: String,
}
fn valid(id: &str) -> bool {
    (1..=36).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn root() -> Result<PathBuf> {
    let root = std::env::current_exe()?
        .parent()
        .context("exe")?
        .join("plugins");
    regular(&root, true)?;
    Ok(root)
}
pub fn available() -> Vec<String> {
    let Ok(dir) = root().and_then(|r| Ok(std::fs::read_dir(r)?)) else {
        return vec![];
    };
    let mut names: Vec<_> = dir
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| valid(id))
        .take(16)
        .collect();
    names.sort();
    names
}
struct Bundle {
    spec: Spec,
    digest: String,
    wasm: Vec<u8>,
}
impl Bundle {
    fn load(root: &Path, id: &str) -> Result<Self> {
        ensure!(valid(id), "插件路径无效");
        regular(root, true)?;
        let dir = root.join(id);
        regular(&dir, true)?;
        let json = read(&dir.join("plugin.json"), 2048)?;
        let spec: Spec = serde_json::from_slice(&json)?;
        ensure!(
            spec.id == id
                && spec.abi == 1
                && spec.version > 0
                && spec.permission == "present.choose"
                && spec.module == "main.wasm",
            "插件权限、入口或版本无效"
        );
        let wasm = read(&dir.join("main.wasm"), MAX as u64)?;
        let digest = format!(
            "{:x}",
            Sha256::new()
                .chain_update((json.len() as u32).to_le_bytes())
                .chain_update(json)
                .chain_update(&wasm)
                .finalize()
        );
        Ok(Self { spec, digest, wasm })
    }
}
fn interpret(bytes: &[u8], counter: i32) -> Result<u8> {
    ensure!(!bytes.is_empty() && bytes.len() <= MAX);
    let mut cfg = Config::default();
    cfg.consume_fuel(true);
    let engine = Engine::new(&cfg);
    let module = Module::new(&engine, bytes)?;
    ensure!(module.imports().next().is_none(), "不允许导入宿主接口");
    let limits = StoreLimitsBuilder::new()
        .instances(1)
        .memories(1)
        .memory_size(262144)
        .tables(0)
        .trap_on_grow_failure(true)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|l| l);
    store.set_fuel(50000)?;
    let instance = Linker::new(&engine).instantiate_and_start(&mut store, &module)?;
    let result = instance
        .get_typed_func::<i32, i32>(&store, "choose")?
        .call(&mut store, counter)?;
    ensure!((0..=2).contains(&result), "无效动作");
    Ok(result as u8)
}
pub fn worker() -> Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take((MAX + 5) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() >= 4);
    let action = interpret(&bytes[4..], i32::from_le_bytes(bytes[..4].try_into()?))?;
    std::io::stdout().write_all(&[action])?;
    Ok(())
}
fn isolated(bytes: &[u8], counter: i32, timeout: Duration) -> Result<u8> {
    run_worker(
        bytes,
        counter,
        timeout,
        &AtomicBool::new(false),
        &std::env::current_exe()?,
    )
}
fn run_worker(
    bytes: &[u8],
    counter: i32,
    timeout: Duration,
    cancel: &AtomicBool,
    exe: &Path,
) -> Result<u8> {
    ensure!(!cancel.load(Ordering::Acquire), "已撤销");
    let mut child = Command::new(exe)
        .arg("--wasm-worker")
        .creation_flags(0x08000000)
        .env_clear()
        .env(
            "SystemRoot",
            std::env::var_os("SystemRoot").context("SystemRoot")?,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    let result = (|| -> Result<u8> {
        let mut pipe = child.stdin.take().context("worker")?;
        let mut data = counter.to_le_bytes().to_vec();
        data.extend_from_slice(bytes);
        let writer = std::thread::Builder::new().spawn(move || pipe.write_all(&data))?;
        loop {
            ensure!(!cancel.load(Ordering::Acquire), "已撤销");
            ensure!(start.elapsed() < timeout, "插件超时，已终止");
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "插件执行失败或超过资源配额");
                writer
                    .join()
                    .map_err(|_| anyhow::anyhow!("worker input"))??;
                let mut out = Vec::new();
                child
                    .stdout
                    .take()
                    .context("response")?
                    .take(2)
                    .read_to_end(&mut out)?;
                ensure!(matches!(out.as_slice(), [0..=2]), "无效响应");
                return Ok(out[0]);
            }
            std::thread::sleep(Duration::from_millis(5))
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
#[derive(Clone)]
pub struct Job(Vec<u8>, i32, Arc<AtomicBool>);
impl Job {
    pub fn cancellation(&self) -> Arc<AtomicBool> {
        self.2.clone()
    }
    pub fn execute(&self) -> Result<u8> {
        run_worker(
            &self.0,
            self.1,
            Duration::from_millis(800),
            &self.2,
            &std::env::current_exe()?,
        )
    }
}
#[derive(Default)]
pub struct Session {
    grant: Option<(String, String, u32)>,
}
impl Session {
    pub fn revoke(&mut self) {
        self.grant = None;
    }
    fn permit(
        &mut self,
        b: &Bundle,
        role: &str,
        approve: impl FnOnce(&str) -> bool,
    ) -> Result<i32> {
        if let Some((r, d, n)) = &mut self.grant
            && r == role
            && d == &b.digest
        {
            *n = n.wrapping_add(1);
            return Ok((*n - 1) as i32);
        }
        self.revoke();
        let q = format!(
            "{}  v{}  ·  {}\nSHA-256 {}\n\n仅提供调用序号，允许返回无动作、挥手或当前角色的附加动作。无网络、文件、记忆或桌面输入接口。\n\n允许在本次会话中运行？可在插件菜单撤销。",
            b.spec.id, b.spec.version, role, b.digest
        );
        ensure!(approve(&q), "未授权插件");
        self.grant = Some((role.to_string(), b.digest.clone(), 1));
        Ok(0)
    }
    pub fn authorize(
        &mut self,
        id: &str,
        role: &str,
        approve: impl FnOnce(&str) -> bool,
    ) -> Result<Job> {
        let b = Bundle::load(&root()?, id).inspect_err(|_| self.revoke())?;
        let seq = self.permit(&b, role, approve)?;
        Ok(Job(b.wasm, seq, Arc::default()))
    }
    pub fn run(&mut self, id: &str, role: &str, approve: impl FnOnce(&str) -> bool) -> Result<u8> {
        let result = self.authorize(id, role, approve).and_then(|j| j.execute());
        if result.is_err() {
            self.revoke()
        }
        result
    }
}
pub fn verify() -> Result<()> {
    let mut session = Session::default();
    ensure!(session.run("hello", "whale", |_| false).is_err());
    ensure!(session.run("hello", "whale", |_| true)? == 1);
    ensure!(session.run("hello", "whale", |_| false)? == 2);
    session.revoke();
    ensure!(session.run("hello", "whale", |_| false).is_err());
    let bytes = Bundle::load(&root()?, "hello")?.wasm;
    ensure!(isolated(&bytes, 0, Duration::ZERO).is_err());
    ensure!(isolated(b"invalid", 0, Duration::from_secs(1)).is_err());
    ensure!(isolated(&bytes, 0, Duration::from_secs(1))? == 1);
    ensure!(
        run_worker(
            &bytes,
            0,
            Duration::from_millis(800),
            &AtomicBool::new(false),
            &std::env::current_exe()?.join("absent-worker.exe")
        )
        .is_err()
    );
    let make = |b: Vec<u8>| Job(b, 0, Arc::default());
    let canceled = make(bytes.clone());
    canceled.cancellation().store(true, Ordering::Release);
    ensure!(canceled.execute().is_err());
    crate::runtime::verify_worker(make(bytes), make(b"invalid".to_vec()))?;
    println!("wasm=ok denied/revoked=blocked deadline=terminated invalid=isolated recovery=ok");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_limits_and_traps() -> Result<()> {
        for body in [
            "(memory 5) (func (export \"choose\") (param i32)(result i32) i32.const 1)",
            "(memory 1) (func (export \"choose\") (param i32)(result i32) i32.const 4 memory.grow drop i32.const 1)",
            "(func (export \"choose\") (param i32)(result i32) (loop br 0) unreachable)",
            "(func (export \"choose\") (param i32)(result i32) unreachable)",
            "(func (export \"choose\") (param i32)(result i32) i32.const 3)",
            "(import \"host\" \"file\" (func)) (func (export \"choose\") (param i32)(result i32) i32.const 1)",
        ] {
            assert!(interpret(&wat::parse_str(format!("(module {body})"))?, 0).is_err());
        }
        let demo = wat::parse_str(include_str!("../plugins/hello/main.wat"))?;
        assert_eq!(&demo, include_bytes!("../plugins/hello/main.wasm"));
        assert_eq!(interpret(&demo, 1)?, 2);
        Ok(())
    }
    #[test]
    fn path_role_and_digest() -> Result<()> {
        let path = Path::new("plugins");
        for name in ["../hello", "..", "a/b", "a:b", "C:\\x", "hello."] {
            assert!(Bundle::load(path, name).is_err());
        }
        let mut b = Bundle::load(path, "hello")?;
        let mut s = Session::default();
        s.permit(&b, "whale", |_| true)?;
        assert!(s.permit(&b, "maple", |_| false).is_err());
        s.permit(&b, "whale", |_| true)?;
        b.digest.push('0');
        assert!(s.permit(&b, "whale", |_| false).is_err());
        Ok(())
    }
}

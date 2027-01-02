//! Synchronous API for background workers only. Both write and read share a deadline.
use crate::protocol::{identity, line, read};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufReader, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::Cryptography::*,
    System::JobObjects::*,
};
pub fn token() -> Result<String> {
    let mut b = [0u8; 16];
    ensure!(
        unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                b.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } == 0
    );
    Ok(format!("{:032x}", u128::from_le_bytes(b)))
}
#[path = "container.rs"]
mod container;
enum Worker {
    Native(Child),
    Isolated(container::Child),
}
struct Job(HANDLE);
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Job {
    fn create(isolate: bool) -> Result<Self> {
        unsafe {
            let j = Self(CreateJobObjectW(std::ptr::null(), std::ptr::null()));
            ensure!(!j.0.is_null());
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if isolate {
                limits.BasicLimitInformation.LimitFlags |=
                    JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_JOB_MEMORY;
                limits.BasicLimitInformation.ActiveProcessLimit = 1;
                limits.JobMemoryLimit = 256 * 1024 * 1024;
            }
            ensure!(
                SetInformationJobObject(
                    j.0,
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of_val(&limits) as u32
                ) != 0
            );
            Ok(j)
        }
    }
}
#[derive(Debug)]
pub(crate) enum Fault {
    Rpc(i64, String),
    Protocol(&'static str),
    Exited,
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rpc(code, msg) => write!(f, "RPC {code} {msg}"),
            Self::Protocol(msg) => f.write_str(msg),
            Self::Exited => f.write_str("插件进程提前退出"),
        }
    }
}
impl std::error::Error for Fault {}
fn reply(x: Value, id: &str) -> Result<Value> {
    ensure!(
        x["id"] == id && x.get("result").is_some() != x.get("error").is_some(),
        Fault::Protocol("无效或过期的回复")
    );
    if let Some(e) = x.get("error") {
        let code = e["code"]
            .as_i64()
            .ok_or(Fault::Protocol("缺少 RPC 错误码"))?;
        return Err(Fault::Rpc(
            code,
            e["message"]
                .as_str()
                .unwrap_or("服务拒绝请求")
                .chars()
                .take(320)
                .collect(),
        )
        .into());
    }
    Ok(x["result"].clone())
}
pub struct Process {
    child: Worker,
    job: Job,
    tx: mpsc::SyncSender<Vec<u8>>,
    rx: mpsc::Receiver<Result<Value>>,
    id: u64,
    pub cancel: Arc<AtomicBool>,
    pub method: String,
    active: bool,
}
impl Process {
    pub fn connect(
        cmd: Command,
        manifest: &Value,
        qa: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self> {
        Self::start(cmd, manifest, qa, cancel, false)
    }
    pub fn isolated(
        cmd: Command,
        manifest: &Value,
        qa: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self> {
        Self::start(cmd, manifest, qa, cancel, true)
    }
    fn start(
        mut cmd: Command,
        manifest: &Value,
        qa: bool,
        cancel: Arc<AtomicBool>,
        isolate: bool,
    ) -> Result<Self> {
        let job = Job::create(isolate)?;
        type Handles = (Worker, Box<dyn Write + Send>, Box<dyn std::io::Read + Send>);
        let (child, mut input, output): Handles = if isolate {
            let (c, i, o) =
                container::launch(std::path::Path::new(cmd.get_program()), job.0, manifest)?;
            (Worker::Isolated(c), Box::new(i), Box::new(o))
        } else {
            let mut child = cmd
                .creation_flags(0x08000000)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(if qa { Stdio::inherit() } else { Stdio::null() })
                .spawn()?;
            if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0 {
                let _ = child.kill();
                let _ = child.wait();
                bail!("无法监管能力进程")
            }
            let input = child.stdin.take().unwrap();
            let output = child.stdout.take().unwrap();
            (Worker::Native(child), Box::new(input), Box::new(output))
        };
        let mut output = BufReader::new(output);
        let (tx, requests) = mpsc::sync_channel::<Vec<u8>>(1);
        let (results, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            while let Ok(v) = requests.recv() {
                let res = (|| {
                    input.write_all(&v)?;
                    input.flush()?;
                    read(&mut output)
                })();
                if results.send(res).is_err() {
                    break;
                }
            }
        });
        let mut s = Self {
            job,
            child,
            tx,
            rx,
            id: 0,
            cancel,
            method: manifest["provides"][0]["method"]
                .as_str()
                .context("missing method")?
                .into(),
            active: false,
        };
        let reply=s.request("initialize",json!({"instance":token()?,"protocol":1,"mode":if qa{"replay"}else{"live"},"grants":manifest["permissions"]}),5000)?;
        ensure!(
            reply == identity(manifest),
            Fault::Protocol("插件身份或服务版本不一致")
        );
        s.active = true;
        Ok(s)
    }
    pub fn call(&mut self, p: Value) -> Result<Value> {
        let method = self.method.clone();
        let timeout = if method == "desktop.request"
            && matches!(p["op"].as_str(), Some("menu" | "command"))
        {
            600000
        } else if method == "desktop.export" {
            20000
        } else if method == "desktop.request" {
            15000
        } else {
            2000
        };
        self.request(&method, p, timeout)
    }
    fn request(&mut self, method: &str, p: Value, ms: u64) -> Result<Value> {
        self.id += 1;
        let id = format!("h-{}", self.id);
        self.tx
            .try_send(line(
                &json!({"jsonrpc":"2.0","method":method,"id":id,"params":p}),
            )?)
            .map_err(|_| anyhow::anyhow!("插件管道已断开"))?;
        let until = Instant::now() + Duration::from_millis(ms);
        let x = loop {
            if method != "shutdown" && self.cancel.load(Ordering::Acquire) {
                self.active = false;
                bail!("已撤销请求")
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.active = false;
                bail!("插件响应超时")
            }
            match self.rx.recv_timeout(left.min(Duration::from_millis(30))) {
                Ok(Ok(x)) => break x,
                Ok(Err(e)) => {
                    self.active = false;
                    if match &mut self.child {
                        Worker::Native(c) => matches!(c.try_wait(), Ok(Some(_))),
                        Worker::Isolated(c) => c.exited(30),
                    } {
                        return Err(Fault::Exited.into());
                    }
                    if e.is::<std::io::Error>() {
                        return Err(e);
                    }
                    return Err(Fault::Protocol("来源返回了损坏的协议帧").into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => bail!("插件失联"),
            }
        };
        reply(x, &id)
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if self.active {
            let _ = self.request("shutdown", json!({}), 450);
        }
        let until = Instant::now() + Duration::from_millis(250);
        while self.active && Instant::now() < until {
            if match &mut self.child {
                Worker::Native(c) => matches!(c.try_wait(), Ok(Some(_))),
                Worker::Isolated(c) => c.exited(0),
            } {
                return;
            }
            std::thread::sleep(Duration::from_millis(8))
        }
        unsafe {
            TerminateJobObject(self.job.0, 1);
        }
        if let Worker::Native(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_rpc_fault() {
        for code in [-32001, -32002, -32003] {
            let e = reply(
                json!({"id":"ok","error":{"code":code,"message":"same"}}),
                "ok",
            )
            .unwrap_err();
            assert!(matches!(e.downcast_ref::<Fault>(),Some(Fault::Rpc(c,_)) if *c==code));
        }
    }
    #[test]
    fn invalid_frames() {
        for v in [
            vec![b'x'; 262146],
            b"{bad}\n".to_vec(),
            b"{\"jsonrpc\":\"2.0\",\"id\":\"x\"}".to_vec(),
            b"[]\n".to_vec(),
        ] {
            assert!(read(&mut &v[..]).is_err())
        }
    }
}

use crate::tasks::MAX_LINE;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, Cryptography::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};

const PREFIX: &str = r"\\.\pipe\HaiyuePet-v1-";
pub fn home() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?).join("HaiyuePet"))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Locator {
    v: u8,
    pipe: String,
}
pub fn send(dir: &Path, bytes: &[u8]) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let file = dir.join("listener.json");
    ensure!(file.metadata()?.len() <= 256);
    let l: Locator = serde_json::from_slice(&std::fs::read(file)?)?;
    let suffix = l.pipe.strip_prefix(PREFIX).context("bad endpoint")?;
    ensure!(l.v == 1 && suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit()));
    ensure!(bytes.len() <= MAX_LINE && !bytes.contains(&b'\n'));
    let mut writer = std::fs::OpenOptions::new()
        .write(true)
        .read(true)
        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
        .open(l.pipe)?;
    let mut line = bytes.to_vec();
    line.push(b'\n');
    writer.write_all(&line)?;
    Ok(())
}

struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn check(ok: i32) -> Result<()> {
    if ok == 0 {
        Err(std::io::Error::last_os_error().into())
    } else {
        Ok(())
    }
}

// Grant access to the token user explicitly. The token owner may instead
// be Administrators for an elevated desktop process.
pub(crate) fn sid() -> Result<String> {
    unsafe {
        let mut token = null_mut();
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let token = Owned(token);
        let mut storage = [0usize; 128];
        let mut needed = 0;
        check(GetTokenInformation(
            token.0,
            TokenUser,
            storage.as_mut_ptr().cast(),
            size_of_val(&storage) as u32,
            &mut needed,
        ))?;
        let user = &*storage.as_ptr().cast::<TOKEN_USER>();
        let mut ptr = null_mut();
        check(ConvertSidToStringSidW(user.User.Sid, &mut ptr))?;
        let _sid = Local(ptr.cast());
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16(std::slice::from_raw_parts(ptr, len))?;
        Ok(sid)
    }
}
fn descriptor() -> Result<Local> {
    let sid = sid()?;
    unsafe {
        let sddl: Vec<_> = format!("D:P(A;;GA;;;{sid})\0").encode_utf16().collect();
        let mut sd = null_mut();
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ))?;
        Ok(Local(sd))
    }
}

struct Peer {
    handle: Owned,
    connected: bool,
    buf: Vec<u8>,
    tail: Vec<u8>,
    seen: Instant,
}
impl Peer {
    fn pump(&mut self, id: usize, out: &mut Vec<Input>) -> Result<()> {
        unsafe {
            let h = self.handle.0;
            if !self.connected {
                if ConnectNamedPipe(h, null_mut()) == 0 {
                    match GetLastError() {
                        ERROR_PIPE_LISTENING => return Ok(()),
                        ERROR_PIPE_CONNECTED | ERROR_NO_DATA => {}
                        _ => anyhow::bail!("connect"),
                    }
                }
                self.connected = true;
                self.seen = Instant::now();
            }
            if !self.tail.is_empty() {
                let tail = std::mem::take(&mut self.tail);
                return self.consume(id, out, &tail);
            }
            let mut buf = [0u8; 8192];
            let mut n = 0;
            if ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut n, null_mut()) == 0 {
                if GetLastError() == ERROR_NO_DATA && self.seen.elapsed() < Duration::from_secs(15)
                {
                    return Ok(());
                }
                anyhow::bail!("closed");
            }
            ensure!(n > 0);
            self.seen = Instant::now();
            self.consume(id, out, &buf[..n as usize])
        }
    }
    // At most 8 peers × 16 complete packets per tick. Keep the unread portion
    // of a single ReadFile rather than penalizing an unrelated connection.
    fn consume(&mut self, id: usize, out: &mut Vec<Input>, bytes: &[u8]) -> Result<()> {
        let mut count = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if count == 16 {
                self.tail.extend_from_slice(&bytes[i..]);
                break;
            }
            if b == b'\n' {
                count += 1;
                out.push(Input::Data(id, std::mem::take(&mut self.buf)));
            } else {
                ensure!(self.buf.len() < MAX_LINE);
                self.buf.push(b);
            }
        }
        Ok(())
    }
}
pub enum Input {
    Data(usize, Vec<u8>),
    Closed(usize),
}
pub struct Server {
    peers: Vec<Peer>,
    path: PathBuf,
    locator: Vec<u8>,
}
impl Server {
    pub fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let mut bytes = [0u8; 16];
        ensure!(
            unsafe {
                BCryptGenRandom(
                    null_mut(),
                    bytes.as_mut_ptr(),
                    16,
                    BCRYPT_USE_SYSTEM_PREFERRED_RNG,
                )
            } == 0
        );
        let pipe = format!("{PREFIX}{:032x}", u128::from_le_bytes(bytes));
        let wide: Vec<_> = pipe.encode_utf16().chain([0]).collect();
        let sd = descriptor()?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let mut peers = Vec::new();
        for i in 0..8 {
            let flags = PIPE_ACCESS_DUPLEX
                | if i == 0 {
                    FILE_FLAG_FIRST_PIPE_INSTANCE
                } else {
                    0
                };
            let h = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    flags,
                    PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT | PIPE_TYPE_BYTE,
                    8,
                    4096,
                    65536,
                    0,
                    &sa,
                )
            };
            if h == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error().into());
            }
            peers.push(Peer {
                handle: Owned(h),
                connected: false,
                buf: Vec::new(),
                tail: Vec::new(),
                seen: Instant::now(),
            });
        }
        let locator = serde_json::to_vec(&Locator { v: 1, pipe })?;
        let path = dir.join("listener.json");
        let temp = dir.join(format!("listener-{}.tmp", std::process::id()));
        std::fs::write(&temp, &locator)?;
        std::fs::rename(temp, &path)?;
        Ok(Self {
            peers,
            path,
            locator,
        })
    }
    pub fn poll(&mut self) -> Vec<Input> {
        let mut out = Vec::new();
        for (i, peer) in self.peers.iter_mut().enumerate() {
            if peer.pump(i, &mut out).is_err() {
                unsafe {
                    DisconnectNamedPipe(peer.handle.0);
                }
                peer.connected = false;
                peer.buf.clear();
                peer.tail.clear();
                out.push(Input::Closed(i));
            }
        }
        out
    }
    pub fn navigate(&self, peer: usize, project: &str, id: &str) -> Result<()> {
        let p = self.peers.get(peer).context("disconnected")?;
        ensure!(p.connected);
        let msg = format!(
            "{}\n",
            serde_json::json!({"v":1,"project":project,"open":id})
        );
        self.write(p, &msg)
    }
    pub fn ack(&self, peer: usize, seq: u64, accepted: bool) -> Result<()> {
        let p = self.peers.get(peer).context("disconnected")?;
        self.write(
            p,
            &format!(
                "{}\n",
                serde_json::json!({"v":1,"ack":seq,"accepted":accepted})
            ),
        )
    }
    fn write(&self, p: &Peer, msg: &str) -> Result<()> {
        ensure!(p.connected);
        let mut n = 0;
        unsafe {
            check(WriteFile(
                p.handle.0,
                msg.as_ptr(),
                msg.len() as u32,
                &mut n,
                null_mut(),
            ))?;
        }
        ensure!(n as usize == msg.len());
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if std::fs::read(&self.path).is_ok_and(|x| x == self.locator) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fair_batch_keeps_tail_and_does_not_evict_other_peers() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("pet-pipe-fair-{}", std::process::id()));
        let mut server = Server::new(&dir)?;
        let locator: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("listener.json"))?)?;
        let connect = || {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(locator["pipe"].as_str().unwrap())
        };
        let mut a = connect()?;
        let mut b = connect()?;
        a.write_all("a\n".repeat(135).as_bytes())?;
        b.write_all(b"b\n")?;
        let batch = server.poll();
        assert!(
            batch
                .iter()
                .any(|v| matches!(v,Input::Data(_,x) if x==b"b"))
        );
        assert_eq!(batch.len(), 17);
        let mut n = 16;
        for _ in 0..9 {
            for packet in server.poll() {
                assert!(matches!(packet,Input::Data(_,x) if x==b"a"));
                n += 1;
            }
        }
        assert_eq!(n, 135);
        drop((a, b, server));
        std::fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn one_shot() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("pet-qa-pipe-{}", std::process::id()));
        let mut listener = Server::new(&dir)?;
        for _ in 0..12 {
            send(&dir, b"hello")?;
            assert!(
                listener
                    .poll()
                    .iter()
                    .any(|p| matches!(p,Input::Data(_,x) if x==b"hello"))
            );
            listener.poll();
        }
        drop(listener);
        assert!(send(&dir, b"hello").is_err());
        std::fs::remove_dir(dir)?;
        Ok(())
    }
}

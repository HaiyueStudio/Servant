use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::*;

fn identity(p: &Path) -> Result<String> {
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(p)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    ensure!(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0);
    ensure!(info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0);
    ensure!(info.nFileIndexHigh != 0 || info.nFileIndexLow != 0);
    Ok(format!(
        "{:x}-{:x}-{:x}-{:x}-{:x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}
fn marker(path: &Path) -> Result<Option<String>> {
    let git = path.join(".git");
    match fs::symlink_metadata(&git) {
        Ok(m) => {
            let mut id = identity(&git)?;
            if m.is_file() {
                ensure!(m.len() <= 4096);
                id.push_str(&format!("{:x}", Sha256::digest(fs::read(git)?)));
            }
            Ok(Some(id))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub fn bind(path: &Path) -> Result<(String, String)> {
    ensure!(path.is_absolute() && path.is_dir());
    let p = path.canonicalize()?;
    let root = p.to_str().context("项目路径编码无效")?;
    ensure!(
        p.parent().is_some() && root.starts_with(r"\\?\") && root.as_bytes().get(5) == Some(&b':'),
        "请选择本机项目目录"
    );
    let id = format!(
        "{}:{:?}:{}",
        identity(&p)?,
        marker(&p)?,
        std::env::var("COMPUTERNAME")?
    );
    Ok((root.into(), id))
}
pub fn matches(root: &str, id: &str, cwd: &Path) -> bool {
    (|| -> Result<()> {
        ensure!(!root.is_empty() && cwd.is_absolute());
        let p = Path::new(root);
        let here = cwd.canonicalize()?;
        ensure!(here.starts_with(p));
        ensure!(bind(p)? == (root.to_owned(), id.to_owned()));
        for a in here.ancestors().take_while(|a| *a != p) {
            ensure!(marker(a)?.is_none());
        }
        Ok(())
    })()
    .is_ok()
}
pub fn grant(db: &Connection, s: &str, epoch: &str, id: &str) -> Result<(String, String)> {
    let (root,identity):(String,String)=db.query_row("SELECT root,identity FROM scopes JOIN packages USING(id) WHERE s=? AND epoch=? AND id=? AND enabled AND NOT paused",params![s,epoch,id],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if id == "source.codex" {
        ensure!(
            matches(&root, &identity, Path::new(&root)),
            "项目身份已改变"
        );
    }
    Ok((root, identity))
}
pub fn hash(s: &str, fields: &[&str]) -> String {
    let mut h = Sha256::new();
    h.update(s);
    for v in fields {
        h.update([0]);
        h.update(v);
    }
    format!("{:x}", h.finalize())[..32].to_owned()
}
pub fn record(db: &Connection, s: &str, k: &str, t: &str, stage: &str) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO events(s,k,turn,stage) VALUES(?,?,?,?)",
        params![s, k, t, stage],
    )?;
    Ok(())
}

pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_millis(400))?;
    db.execute_batch("PRAGMA foreign_keys=ON;PRAGMA secure_delete=ON;")?;
    Ok(db)
}
pub fn plain(s: &str, n: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= n
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

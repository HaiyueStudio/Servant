//! Optional project-local Codex hooks. No changes to user-wide settings or trust.
use super::*;
use crate::wardrobe::{read, regular};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Write;
const NAMES: [&str; 6] = [
    "UserPromptSubmit",
    "PermissionRequest",
    "PreToolUse",
    "PostToolUse",
    "Stop",
    "Interrupt",
];
pub(super) struct Plan {
    root: String,
    identity: String,
    token: String,
    exe: PathBuf,
    sha: String,
    created: bool,
}
impl Plan {
    pub(super) fn load(db: &Connection, base: &Path, s: &str) -> Result<Option<Self>> {
        use rusqlite::OptionalExtension;
        let r=db.query_row("SELECT root,identity,hook,hook_sha,hook_created FROM scopes WHERE s=? AND hook IS NOT NULL",[s],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,bool>(4)?))).optional()?;
        let Some((root, identity, token, sha, created)) = r else {
            return Ok(None);
        };
        Self::new(base, root, identity, token, sha, created).map(Some)
    }
    fn new(
        base: &Path,
        root: String,
        identity: String,
        token: String,
        sha: String,
        created: bool,
    ) -> Result<Self> {
        ensure!(
            sha.len() == 64
                && token.len() == 32
                && sha
                    .bytes()
                    .chain(token.bytes())
                    .all(|c| c.is_ascii_hexdigit())
        );
        let exe = base.join(format!("PetHook-{}-{}.exe", &sha[..16], &token[..12]));
        // Windows can return 8.3 directory names (e.g. RUNNER~1) for TEMP.
        // The executable path is double-quoted in command().
        ensure!(
            exe.to_str().is_some_and(|v| v
                .chars()
                .all(|c| c.is_alphanumeric() || " :._-()~\\/".contains(c))),
            "本地数据目录不支持安全的 Hook 命令"
        );
        Ok(Self {
            root,
            identity,
            token,
            exe,
            sha,
            created,
        })
    }
    fn file(&self) -> PathBuf {
        Path::new(&self.root).join(".codex/hooks.json")
    }
    fn command(&self) -> String {
        format!(
            "\"{}\" --codex-hook {}",
            self.exe.to_string_lossy().replace('\\', "/"),
            self.token
        )
    }
    fn write(&self, install: bool) -> Result<()> {
        ensure!(
            scope::matches(&self.root, &self.identity, Path::new(&self.root)),
            "项目身份已改变"
        );
        let file = self.file();
        let dir = file.parent().unwrap();
        if !dir.try_exists()? {
            if !install {
                return Ok(());
            }
            fs::create_dir(dir)?;
        }
        regular(dir, true)?;
        let original = if file.try_exists()? {
            Some(read(&file, 256 * 1024)?)
        } else {
            None
        };
        if original.is_none() && !install {
            return Ok(());
        }
        let mut config: Value = match &original {
            Some(bytes) => {
                serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))?
            }
            None => json!({}),
        };
        let obj = config.as_object_mut().context("Hook 配置格式不支持")?;
        let hooks = obj
            .entry("hooks")
            .or_insert(json!({}))
            .as_object_mut()
            .context("hooks 无效")?;
        let group = json!({"hooks":[{"type":"command","command":self.command(),"timeout":2}]});
        for name in NAMES {
            let list = hooks
                .entry(name)
                .or_insert(json!([]))
                .as_array_mut()
                .context("Hook 组无效")?;
            list.retain(|entry| entry != &group);
            if install {
                list.push(group.clone());
            }
            if list.is_empty() {
                hooks.remove(name);
            }
        }
        let empty = hooks.is_empty() && obj.len() == 1;
        let latest = if file.try_exists()? {
            Some(read(&file, 256 * 1024)?)
        } else {
            None
        };
        ensure!(latest == original, "Hook 文件已被其他程序修改，请重试");
        if !install && self.created && empty {
            fs::remove_file(&file)?;
            return Ok(());
        }
        let tmp = dir.join(format!("{}.tmp", token()?));
        let mut f = File::create_new(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(&config)?)?;
        f.sync_all()?;
        drop(f);
        if let Err(e) = fs::rename(&tmp, &file) {
            let _ = fs::remove_file(tmp);
            return Err(e.into());
        }
        Ok(())
    }
    pub(super) fn cleanup(self) -> Result<()> {
        let result = self.write(false);
        if self.exe.try_exists()? {
            regular(&self.exe, false)?;
            ensure!(
                format!("{:x}", Sha256::digest(read(&self.exe, 64 << 20)?)) == self.sha,
                "转接程序已变化，请核实 {}",
                self.exe.display()
            );
            fs::remove_file(&self.exe)
                .with_context(|| format!("转接程序残留 {}", self.exe.display()))?;
        }
        result.with_context(|| format!("入口已停用，请检查 {}", self.file().display()))
    }
}
#[cfg(test)]
#[test]
fn hook_command_supports_short_names_and_rejects_shell_syntax() -> Result<()> {
    let plan = |base: &str| {
        Plan::new(
            Path::new(base),
            String::new(),
            String::new(),
            "a".repeat(32),
            "b".repeat(64),
            false,
        )
    };
    let command = plan(r"C:\Users\RUNNER~1\AppData\Local\Pet Data")?.command();
    assert_eq!(
        command,
        format!(
            "\"C:/Users/RUNNER~1/AppData/Local/Pet Data/PetHook-{}-{}.exe\" --codex-hook {}",
            "b".repeat(16),
            "a".repeat(12),
            "a".repeat(32)
        )
    );
    for marker in ["\"", "&", "|", "%", "$", "\n", "\r", ">"] {
        assert!(plan(&format!(r"C:\Users\RUNNER~1\bad{marker}name")).is_err());
    }
    Ok(())
}

impl Hub {
    pub(super) fn local_hooks(&mut self, s: &str, install: bool, exe: &Path) -> Result<()> {
        let base = self.path.parent().unwrap();
        let old = Plan::load(&self.db, base, s)?;
        if !install {
            self.db.execute(
                "UPDATE scopes SET hook=NULL,hook_sha=NULL,hook_created=NULL WHERE s=?",
                [s],
            )?;
            if let Some(plan) = old {
                plan.cleanup()?
            }
            return Ok(());
        }
        ensure!(old.is_none());
        let (root,identity):(String,String)=self.db.query_row("SELECT root,identity FROM scopes JOIN packages USING(id) WHERE s=? AND owner=? AND enabled AND NOT paused AND id='source.codex'",[s,&self.owner],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(scope::matches(&root, &identity, Path::new(&root)));
        let bytes = read(exe, 64 << 20)?;
        let sha = format!("{:x}", Sha256::digest(&bytes));
        let created = !Path::new(&root).join(".codex/hooks.json").try_exists()?;
        let p = Plan::new(base, root, identity, token()?, sha, created)?;
        let mut file = File::create_new(&p.exe)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        if let Err(e) = p.write(true) {
            let _ = fs::remove_file(&p.exe);
            return Err(e);
        }
        if let Err(e) = self.db.execute(
            "UPDATE scopes SET hook=?,hook_sha=?,hook_created=? WHERE s=?",
            params![p.token, p.sha, p.created, s],
        ) {
            p.cleanup()?;
            return Err(e.into());
        }
        Ok(())
    }
}

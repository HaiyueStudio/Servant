//! Host-owned SQLite snapshots shared with the external appearance manager.
use crate::appearance::store;
use crate::{
    avatar::{self, Bundle},
    daily::Library,
    roles::{self, Pack},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Open,
    Switch(String),
    Wear(String),
    Preview(String),
    Cancel,
    Install,
    Adopt,
    Disable(String),
    Enable(String),
    Remove(String),
    Rollback(String),
    New(String),
    Refresh,
    ToggleProvider(String, bool),
    RollbackProvider(String),
}
impl Op {
    pub fn changes_scope(&self) -> bool {
        matches!(self, Self::Switch(_) | Self::New(_) | Self::Adopt)
    }
}
pub struct Menu {
    // Connection-local freshness check for this menu, independent of gallery confirmations.
    pub revision: i64,
    pub appearance: Option<String>,
    pub parents: std::collections::BTreeMap<String, String>,
    pub providers: Vec<(String, String, bool, bool)>,
    pub profiles: Vec<(String, String)>,
    pub installed: Vec<(String, String, bool, bool)>,
    pub available: Vec<String>,
    pub skin: String,
    pub preview: Option<String>,
}
pub struct Screen {
    pub pack: Pack,
    pub library: Library,
    pub menu: Menu,
}
pub struct Catalog {
    db: Connection,
    root: PathBuf,
    preview: Option<Bundle>,
}
pub(crate) fn put(db: &Connection, b: &Bundle) -> Result<()> {
    db.execute(
        "INSERT INTO skin(id,name,version,digest,data,slot) VALUES(?,?,?,?,?,0)",
        params![b.id, b.name, b.version, b.digest(), b.data],
    )?;
    Ok(())
}
pub(crate) fn get(db: &Connection, id: &str, slot: u8) -> Result<Bundle> {
    let (b,d)=db.query_row("SELECT name,version,data,digest FROM skin WHERE id=? AND slot=? AND length(data)<=67108864",
    (id,slot),|r|Ok((Bundle{id:id.into(),name:r.get(0)?,version:r.get(1)?,data:r.get(2)?},r.get::<_,String>(3)?)))?;
    ensure!(b.digest() == d, "形象缓存受损");
    Ok(b)
}
fn create_profile(tx: &Connection, id: &str) -> Result<String> {
    let b = get(tx, id, 0)?;
    let count: i64 = tx.query_row("SELECT count(*) FROM actor", [], |r| r.get(0))?;
    ensure!(count < 32, "档案数已达上限");
    let actor: String = tx.query_row("SELECT 'pet-'||lower(hex(randomblob(16)))", [], |r| {
        r.get(0)
    })?;
    let mut name = b.name;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM actor WHERE name=?)",
        [&name],
        |r| r.get::<_, bool>(0),
    )? {
        name = format!("{name} · {}", count + 1);
    }
    tx.execute("INSERT INTO actor VALUES(?,?,?)", (&actor, name, id))?;
    Ok(actor)
}
pub(crate) fn setup(db: &Connection) -> Result<()> {
    db.busy_timeout(std::time::Duration::from_millis(150))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON;
          CREATE TABLE IF NOT EXISTS skin(id TEXT,name TEXT,version TEXT,digest TEXT,data BLOB,slot INTEGER,PRIMARY KEY(id,slot));
          CREATE TABLE IF NOT EXISTS actor(id TEXT PRIMARY KEY,name TEXT NOT NULL,skin TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS disabled(id TEXT PRIMARY KEY);
          CREATE TABLE IF NOT EXISTS active(singleton INTEGER PRIMARY KEY CHECK(singleton=1),profile TEXT NOT NULL);")?;
    store::setup(db)
}
fn data_version(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA data_version", [], |r| r.get(0))?)
}
impl Catalog {
    pub fn new(mut db: Connection, root: PathBuf, initial: &str) -> Result<Self> {
        setup(&db)?;
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM active)", [], |r| {
            r.get::<_, bool>(0)
        })? {
            let tx = db.transaction()?;
            for (id, name) in [("whale", "小鲸"), ("maple", "小枫")] {
                let skin = format!("haiyue.{id}");
                if !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM skin WHERE id=? AND slot=0)",
                    [&skin],
                    |r| r.get::<_, bool>(0),
                )? && crate::wardrobe::regular(&root, true).is_ok()
                    && let Ok(b) = Bundle::read_at(&root.join(&skin))
                    && b.decode(roles::profile(id, name)?).is_ok()
                {
                    put(&tx, &b)?;
                }
                tx.execute("INSERT INTO actor VALUES(?,?,?)", (id, name, skin))?;
            }
            tx.execute(
                "INSERT INTO active VALUES(1,?)",
                [if initial == "maple" { "maple" } else { "whale" }],
            )?;
            tx.commit()?;
        }
        Ok(Self {
            db,
            root,
            preview: None,
        })
    }
    pub fn change(&mut self, op: Op) -> Result<Screen> {
        self.load(op, None, None)
    }
    pub fn apply_menu(&mut self, op: Op, actor: &str, seen: i64) -> Result<Screen> {
        // A local confirmation may be open while a second process upgrades
        // or replaces its target. Cancel and refresh are always read-only.
        let expected = (!matches!(op, Op::Refresh | Op::Cancel)).then_some(seen);
        self.load(op, Some(actor), expected)
    }
    pub fn observe(&mut self, actor: &str, revision: i64) -> Result<Option<Box<Screen>>> {
        // SQLite changes this connection's data_version on *external commits*.
        // Never enumerate assets, decode atlases or update settings on idle ticks.
        if self.preview.is_some() || data_version(&self.db)? == revision {
            return Ok(None);
        }
        let snapshot = self.load(Op::Refresh, Some(actor), None)?;
        // A writer waiting for the read transaction can commit on release.
        // Coalesce superseded results instead of briefly showing an old skin.
        if data_version(&self.db)? != snapshot.menu.revision {
            return Ok(None);
        }
        Ok(Some(Box::new(snapshot)))
    }
    fn load(&mut self, op: Op, expected: Option<&str>, seen: Option<i64>) -> Result<Screen> {
        let tx = self.db.transaction()?;
        let mut pending = None;
        let active: String = tx.query_row("SELECT profile FROM active", [], |r| r.get(0))?;
        if let Some(actor) = expected {
            ensure!(actor == active, "当前档案已变化，请重新启动桌宠后核对");
        }
        // The preceding read pins the snapshot before we take its version.
        let revision = data_version(&tx)?;
        ensure!(
            seen.is_none_or(|v| v == revision),
            "形象库已更新，请取消预览或刷新后重新选择"
        );
        let persist = matches!(op, Op::Adopt | Op::Install | Op::Wear(_) | Op::New(_));
        let mut actor = active.clone();
        match &op {
            Op::Open | Op::Cancel | Op::Refresh => {}
            Op::Switch(id) => actor = id.clone(),
            Op::ToggleProvider(id, on) => store::toggle(&tx, id, *on)?,
            Op::RollbackProvider(id) => store::rollback(&tx, id)?,
            Op::New(id) => {
                actor = create_profile(&tx, id)?;
            }
            Op::Disable(id) => {
                tx.execute(
                    "INSERT OR IGNORE INTO disabled SELECT id FROM skin WHERE id=? AND slot=0",
                    [id],
                )?;
            }
            Op::Enable(id) => {
                tx.execute("DELETE FROM disabled WHERE id=?", [id])?;
            }
            Op::Wear(id) => {
                get(&tx, id, 0)?;
                tx.execute("UPDATE actor SET skin=? WHERE id=?", (id, &actor))?;
            }
            Op::Preview(id) => {
                ensure!(!store::managed(&tx, id)?, "请使用素材包管理命令升级");
                ensure!(avatar::sources(&self.root).contains(id), "形象源已失效");
                pending = Some(Bundle::read_at(&self.root.join(id))?);
            }
            Op::Install | Op::Adopt => {
                let b = self.preview.as_ref().context("请先预览")?;
                ensure!(
                    !store::managed(&tx, &b.id)?,
                    "素材包已由形象插件接管，请刷新"
                );
                let current: Option<String> = tx
                    .query_row(
                        "SELECT digest FROM skin WHERE id=? AND slot=0",
                        [&b.id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if current.as_ref() != Some(&b.digest()) {
                    if current.is_some() {
                        tx.execute("DELETE FROM skin WHERE id=? AND slot=1", [&b.id])?;
                        tx.execute("UPDATE skin SET slot=1 WHERE id=? AND slot=0", [&b.id])?;
                    }
                    ensure!(
                        tx.query_row("SELECT COUNT(*) FROM skin WHERE slot=0", [], |r| r
                            .get::<_, i64>(0))?
                            < 32,
                        "已达安装上限"
                    );
                    put(&tx, b)?;
                }
                tx.execute("DELETE FROM disabled WHERE id=?", [&b.id])?;
                if op == Op::Adopt {
                    actor = create_profile(&tx, &b.id)?;
                } else {
                    tx.execute("UPDATE actor SET skin=? WHERE id=?", (&b.id, &actor))?;
                }
            }
            Op::Remove(id) => {
                tx.execute("DELETE FROM disabled WHERE id=?", [id])?;
                ensure!(
                    tx.execute("DELETE FROM skin WHERE id=?", [id])? > 0,
                    "形象未安装"
                );
            }
            Op::Rollback(id) => {
                // Replacing a package must not change the current actor's outfit.
                store::rollback_asset(&tx, id)?;
            }
        }
        let (name, mut skin): (String, String) =
            tx.query_row("SELECT name,skin FROM actor WHERE id=?", [&actor], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let character = || roles::profile(&actor, &name);
        let decode = |b: &Bundle, slot: u8| -> Result<_> {
            let (pack, mut library) = b.decode(character()?)?;
            let provider = match store::resolve(&tx, b, slot, &mut library)? {
                Some(description) => Some(description),
                None => crate::appearance::apply(&self.root, &b.id, &b.version, &mut library),
            };
            Ok((pack, library, provider))
        };
        let (pack, library, appearance) = if let Some(b) = &pending {
            skin = b.id.clone();
            decode(b, 0)?
        } else {
            let disabled: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM disabled WHERE id=?)",
                [&skin],
                |r| r.get(0),
            )?;
            let load = |slot| {
                ensure!(!disabled, "形象已停用");
                if slot == 1 && store::managed(&tx, &skin)? {
                    ensure!(store::safe_fallback(&tx, &skin)?, "不能绕过形象插件绑定");
                }
                decode(&get(&tx, &skin, slot)?, slot)
            };
            match load(0) {
                Ok(v) => v,
                Err(e) if persist => return Err(e),
                Err(_) => match load(1) {
                    Ok(v) => v,
                    Err(_) => {
                        skin.clear();
                        let pack = Pack::reserve(character()?)?;
                        let lib = avatar::basic(&pack);
                        (pack, lib, None)
                    }
                },
            }
        };
        if actor != active {
            tx.execute("UPDATE active SET profile=? WHERE singleton=1", [actor])?;
        }
        let installed=tx.prepare("SELECT id,name||'  '||version,EXISTS(SELECT 1 FROM skin b WHERE b.id=a.id AND b.slot=1),EXISTS(SELECT 1 FROM disabled d WHERE d.id=a.id) FROM skin a WHERE slot=0 ORDER BY id")?
         .query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
        let profiles = tx
            .prepare("SELECT id,name FROM actor ORDER BY rowid")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut available = vec![];
        for source in avatar::sources(&self.root) {
            if !store::managed(&tx, &source)? {
                available.push(source);
            }
        }
        let menu = Menu {
            revision,
            providers: store::providers(&tx)?,
            parents: tx
                .prepare("SELECT asset,provider FROM appearance_binding WHERE slot=0")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?,
            appearance,
            installed,
            profiles,
            available,
            skin,
            preview: pending
                .as_ref()
                .map(|b| format!("{} {} · {}", b.name, b.version, &b.digest()[..10])),
        };
        tx.commit()?;
        self.preview = pending;
        Ok(Screen {
            pack,
            library,
            menu,
        })
    }
}

#[cfg(test)]
#[path = "cast_tests.rs"]
mod tests;

pub fn old_selection(dir: &std::path::Path) -> Option<String> {
    if dir.join("avatars.sqlite3").exists() {
        return None;
    }
    let path = dir.join("activity.sqlite3");
    crate::wardrobe::regular(&path, false).ok()?;
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .ok()?
        .query_row("SELECT role FROM desktop WHERE singleton=1", [], |r| {
            r.get(0)
        })
        .ok()
}
impl Menu {
    pub fn items(&self) -> Vec<(String, Op, bool)> {
        let mut out = vec![];
        if let Some(name) = &self.preview {
            out.push((format!("安装并新建独立档案 · {name}"), Op::Adopt, false));
            out.push((format!("安装并换装 · {name}"), Op::Install, false));
            out.push(("取消预览".into(), Op::Cancel, false));
            return out;
        }
        for (id, version, on, prior) in &self.providers {
            out.push((
                format!(
                    "{}形象插件 · {id} {version}",
                    if *on { "停用" } else { "启用" }
                ),
                Op::ToggleProvider(id.clone(), !*on),
                false,
            ));
            if *prior {
                out.push((
                    format!("回退形象插件 · {id}"),
                    Op::RollbackProvider(id.clone()),
                    false,
                ));
            }
        }
        for (id, label, prior, disabled) in &self.installed {
            if let Some(key) = self.parents.get(id)
                && !self
                    .providers
                    .iter()
                    .any(|(pid, _, on, _)| pid == key && *on)
            {
                out.push((format!("等待 {key} · {label} · 刷新"), Op::Refresh, false));
            } else if *disabled {
                out.push((format!("启用 · {label}"), Op::Enable(id.clone()), false));
            } else {
                out.push((
                    format!("换装 · {label}"),
                    Op::Wear(id.clone()),
                    self.skin == *id,
                ));
                out.push((
                    format!("新建独立档案 · {label}"),
                    Op::New(id.clone()),
                    false,
                ));
                if *prior {
                    out.push((format!("回退 · {label}"), Op::Rollback(id.clone()), false));
                }
                out.push((format!("停用 · {label}"), Op::Disable(id.clone()), false));
            }
            out.push((format!("卸载 · {label}"), Op::Remove(id.clone()), false));
        }
        for id in &self.available {
            out.push((format!("预览安装 · {id}"), Op::Preview(id.clone()), false));
        }
        out.push(("刷新可安装形象".into(), Op::Refresh, false));
        out
    }
}

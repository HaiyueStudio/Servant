//! Installed provider and asset snapshots share the avatar registry transaction.
//! Only declarations and bounded HYA/PNG data are accepted. No executable hooks.
mod reel;
use super::{Binding, Provider, id, valid_rates, version};
use crate::{
    avatar::Bundle,
    cast,
    daily::Library,
    roles,
    wardrobe::{read, regular},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA foreign_keys=ON;
      CREATE TABLE IF NOT EXISTS appearance_provider(
        id TEXT NOT NULL,slot INTEGER NOT NULL,version TEXT NOT NULL,digest TEXT NOT NULL,data BLOB NOT NULL,
        PRIMARY KEY(id,slot));
      CREATE TABLE IF NOT EXISTS appearance_off(id TEXT PRIMARY KEY);
      CREATE TABLE IF NOT EXISTS appearance_binding(
        asset TEXT NOT NULL,slot INTEGER NOT NULL,provider TEXT NOT NULL,digest TEXT NOT NULL,data BLOB NOT NULL,
        PRIMARY KEY(asset,slot),FOREIGN KEY(asset,slot) REFERENCES skin(id,slot) ON UPDATE CASCADE ON DELETE CASCADE);")?;
    Ok(())
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn provider(db: &Connection, key: &str, slot: u8) -> Result<Provider> {
    let (ver,digest,bytes):(String,String,Vec<u8>)=db.query_row(
        "SELECT version,digest,data FROM appearance_provider WHERE id=? AND slot=? AND length(data)<=8192",
        (key,slot),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).context("缺少形象插件快照")?;
    ensure!(hash(&bytes) == digest, "形象插件缓存校验失败");
    let parent = Provider::parse(&bytes)?;
    ensure!(
        parent.id == key && parent.version == ver,
        "形象插件元数据不一致"
    );
    Ok(parent)
}
fn binding(db: &Connection, asset: &str, slot: u8) -> Result<Option<Binding>> {
    let row:Option<(String,String,Option<Vec<u8>>)>=db.query_row(
        "SELECT provider,digest,CASE WHEN length(data)<=4096 THEN data END FROM appearance_binding WHERE asset=? AND slot=?",
        (asset,slot),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let Some((key, digest, data)) = row else {
        return Ok(None);
    };
    let data = data.context("素材依赖过大")?;
    ensure!(hash(&data) == digest, "素材依赖校验失败");
    let child: Binding = serde_json::from_slice(&data)?;
    ensure!(
        child.provider == key && child.asset == asset,
        "素材依赖标识不一致"
    );
    Ok(Some(child))
}
pub fn managed(db: &Connection, asset: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM appearance_binding WHERE asset=?)",
        [asset],
        |r| r.get(0),
    )?)
}
pub fn safe_fallback(db: &Connection, asset: &str) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM appearance_binding a JOIN appearance_binding b ON a.asset=b.asset AND a.provider=b.provider WHERE a.asset=? AND a.slot=0 AND b.slot=1)",[asset],|r|r.get(0))?)
}
fn combined(mut parent: Provider, child: Binding, b: &Bundle, lib: &mut Library) -> Result<String> {
    ensure!(
        child.asset == b.id
            && child.version == b.version
            && child.digest.as_deref() == Some(&b.digest()),
        "素材包摘要、标识或版本与绑定不一致"
    );
    ensure!(
        parent.id == child.provider
            && child.api == parent.api
            && child.provider_major == Some(version(&parent.version)?[0])
            && valid_rates(&child.rates),
        "形象插件与素材包不兼容"
    );
    parent.rates.extend(child.rates);
    parent.apply(lib)
}
fn enabled_asset(db: &Connection, asset: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM disabled WHERE id=?)",
        [asset],
        |r| r.get(0),
    )?)
}
fn enabled(db: &Connection, key: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM appearance_off WHERE id=?)",
        [key],
        |r| r.get(0),
    )?)
}
pub fn resolve(db: &Connection, b: &Bundle, slot: u8, lib: &mut Library) -> Result<Option<String>> {
    let Some(child) = binding(db, &b.id, slot)? else {
        return Ok(None);
    };
    ensure!(enabled(db, &child.provider)?, "形象插件已停用");
    let parent = provider(db, &child.provider, 0)?;
    combined(parent, child, b, lib).map(Some)
}
fn check(db: &Connection, b: &Bundle, slot: u8) -> Result<()> {
    let (_, mut lib) = b.decode(roles::profile(
        "pet-00000000000000000000000000000000",
        "校验",
    )?)?;
    let child = binding(db, &b.id, slot)?.context("需要独立的素材依赖声明")?;
    combined(provider(db, &child.provider, 0)?, child, b, &mut lib)?;
    Ok(())
}
fn verify_children(db: &Connection, key: &str) -> Result<()> {
    let mut stmt =
        db.prepare("SELECT asset FROM appearance_binding WHERE provider=? AND slot=0")?;
    for row in stmt.query_map([key], |r| r.get::<_, String>(0))? {
        check(db, &cast::get(db, &row?, 0)?, 0)?;
    }
    Ok(())
}
pub fn providers(db: &Connection) -> Result<Vec<(String, String, bool, bool)>> {
    Ok(db
        .prepare(
            "SELECT id,version,
        NOT EXISTS(SELECT 1 FROM appearance_off o WHERE o.id=p.id),
        EXISTS(SELECT 1 FROM appearance_provider b WHERE b.id=p.id AND b.slot=1)
        FROM appearance_provider p WHERE slot=0 ORDER BY id",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
pub fn toggle(db: &Connection, key: &str, on: bool) -> Result<()> {
    if on {
        provider(db, key, 0)?;
        verify_children(db, key)?;
        db.execute("DELETE FROM appearance_off WHERE id=?", [key])?;
    } else {
        ensure!(db.execute("INSERT OR IGNORE INTO appearance_off SELECT id FROM appearance_provider WHERE id=? AND slot=0",[key])?==1,"插件未启用");
    }
    Ok(())
}
pub fn rollback(db: &Connection, key: &str) -> Result<()> {
    provider(db, key, 1)?;
    db.execute(
        "DELETE FROM appearance_provider WHERE id=? AND slot=0",
        [key],
    )?;
    db.execute(
        "UPDATE appearance_provider SET slot=0 WHERE id=? AND slot=1",
        [key],
    )?;
    verify_children(db, key)
}
fn install_provider(db: &Connection, data: &[u8]) -> Result<()> {
    let spec = Provider::parse(data)?;
    let key = &spec.id;
    let digest = hash(data);
    let prior: Option<(String, String)> = db
        .query_row(
            "SELECT version,digest FROM appearance_provider WHERE id=? AND slot=0",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((ver, old)) = prior {
        if digest == old {
            provider(db, key, 0)?;
            return verify_children(db, key);
        }
        ensure!(
            version(&spec.version)? > version(&ver)?,
            "需要更高的插件版本，降级请回退"
        );
        db.execute(
            "DELETE FROM appearance_provider WHERE id=? AND slot=1",
            [key],
        )?;
        db.execute(
            "UPDATE appearance_provider SET slot=1 WHERE id=? AND slot=0",
            [key],
        )?;
    }
    ensure!(
        db.query_row(
            "SELECT count(*) FROM appearance_provider WHERE slot=0",
            [],
            |r| r.get::<_, i64>(0)
        )? < 8,
        "形象插件已满"
    );
    db.execute(
        "INSERT INTO appearance_provider VALUES(?,0,?,?,?)",
        params![key, spec.version, digest, data],
    )?;
    verify_children(db, key)
}
fn install_asset(db: &Connection, b: &Bundle, raw: &[u8]) -> Result<()> {
    let child: Binding = serde_json::from_slice(raw)?;
    let prior: Option<(String, String)> = db
        .query_row(
            "SELECT version,digest FROM skin WHERE id=? AND slot=0",
            [&b.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let digest = hash(raw);
    if let Some((ver, old)) = prior {
        if ver == b.version && old == b.digest() {
            cast::get(db, &b.id, 0)?;
            if binding(db, &b.id, 0)?.is_some() {
                let installed: String = db.query_row(
                    "SELECT digest FROM appearance_binding WHERE asset=? AND slot=0",
                    [&b.id],
                    |r| r.get(0),
                )?;
                ensure!(installed == digest, "同版本不可替换素材绑定");
                return check(db, b, 0);
            }
        } else {
            ensure!(
                version(&b.version)? > version(&ver)?,
                "需要更高的素材版本，降级请回退"
            );
            db.execute("DELETE FROM skin WHERE id=? AND slot=1", [&b.id])?;
            db.execute("UPDATE skin SET slot=1 WHERE id=? AND slot=0", [&b.id])?;
            cast::put(db, b)?;
        }
    } else {
        ensure!(
            db.query_row("SELECT count(*) FROM skin WHERE slot=0", [], |r| r
                .get::<_, i64>(0))?
                < 32,
            "形象包已满"
        );
        cast::put(db, b)?;
    }
    db.execute(
        "INSERT INTO appearance_binding VALUES(?,0,?,?,?)",
        params![b.id, child.provider, digest, raw],
    )?;
    check(db, b, 0)
}
pub fn rollback_asset(db: &Connection, key: &str) -> Result<()> {
    let prior = cast::get(db, key, 1)?;
    if binding(db, key, 1)?.is_some() {
        check(db, &prior, 1)?;
    } else {
        prior.decode(roles::profile(
            "pet-00000000000000000000000000000000",
            "校验",
        )?)?;
    }
    db.execute("DELETE FROM skin WHERE id=? AND slot=0", [key])?;
    db.execute("UPDATE skin SET slot=0 WHERE id=? AND slot=1", [key])?;
    Ok(())
}
fn stamped(mut state: Value, snapshots: Vec<String>) -> Result<Value> {
    let revision = hash(&serde_json::to_vec(&(&state, snapshots))?);
    state["revision"] = json!(revision);
    Ok(state)
}
fn status(db: &Connection) -> Result<Value> {
    let parents = providers(db)?
        .into_iter()
        .map(|(id, version, enabled, previous)| {
            let valid = provider(db, &id, 0).is_ok();
            json!({"id":id,"version":version,"enabled":enabled,"previous":previous,"valid":valid})
        })
        .collect::<Vec<_>>();
    let mut q=db.prepare("SELECT s.id,s.version,b.provider,NOT EXISTS(SELECT 1 FROM disabled d WHERE d.id=s.id),
      EXISTS(SELECT 1 FROM skin old WHERE old.id=s.id AND old.slot=1)
      FROM skin s LEFT JOIN appearance_binding b ON b.asset=s.id AND b.slot=s.slot WHERE s.slot=0 ORDER BY s.id")?;
    let mut rows = q.query([])?;
    let mut assets = vec![];
    while let Some(row) = rows.next()? {
        let asset: String = row.get(0)?;
        let parent: Option<String> = row.get(2)?;
        let state = if !row.get::<_, bool>(3)? {
            "disabled"
        } else if let Some(key) = &parent {
            if !parents.iter().any(|p| p["id"] == *key) {
                "waiting"
            } else if !enabled(db, key)? {
                "paused"
            } else if cast::get(db, &asset, 0)
                .and_then(|b| check(db, &b, 0))
                .is_ok()
            {
                "ready"
            } else {
                "invalid"
            }
        } else {
            "legacy"
        };
        assets.push(
            json!({"id":asset,"version":row.get::<_,String>(1)?,"provider":parent,
            "previous":row.get::<_,bool>(4)?,"state":state}),
        );
    }
    let current=db.query_row("SELECT actor.id,actor.name,actor.skin FROM actor JOIN active ON actor.id=active.profile WHERE active.singleton=1",[],
        |r|Ok(json!({"actor":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"skin":r.get::<_,String>(2)?}))).optional()?;
    // Include rollback slots. An upgrade can change the restoration target
    // without changing the displayed name or whether a backup exists.
    let snapshots=db.prepare(
        "SELECT 'parent:'||id||':'||slot||':'||digest FROM appearance_provider
         UNION ALL SELECT 'art:'||id||':'||slot||':'||digest FROM skin
         UNION ALL SELECT 'link:'||asset||':'||slot||':'||digest FROM appearance_binding ORDER BY 1"
    )?.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<_>>()?;
    stamped(
        json!({"providers":parents,"assets":assets,"current":current,"gallery_api":1}),
        snapshots,
    )
}
pub fn command() -> Result<()> {
    let args = std::env::args().skip(2).collect::<Vec<_>>();
    if let [cmd, dir, binding, parent, key] = args.as_slice()
        && cmd == "reel-source"
    {
        println!(
            "{}",
            reel::source(Path::new(dir), Path::new(binding), Path::new(parent), key)?
        );
        return Ok(());
    }
    let home = crate::pipe::home()?;
    let path = home.join("avatars.sqlite3");
    if let [cmd, asset, key] = args.as_slice()
        && cmd == "reel-asset"
    {
        regular(&home, true)?;
        regular(&path, false)?;
        println!("{}", reel::installed(&path, asset, key)?);
        return Ok(());
    }
    if args == ["status"] && !path.try_exists()? {
        println!(
            "{}",
            stamped(
                json!({"providers":[],"assets":[],"current":null,"gallery_api":1}),
                vec![]
            )?
        );
        return Ok(());
    }
    fs::create_dir_all(&home)?;
    regular(&home, true)?;
    if path.try_exists()? {
        regular(&path, false)?;
    }
    let mut db = Connection::open(path)?;
    cast::setup(&db)?;
    let tx = db.transaction_with_behavior(if args == ["status"] {
        rusqlite::TransactionBehavior::Deferred
    } else {
        rusqlite::TransactionBehavior::Immediate
    })?;
    // Recheck inside the same immediate transaction as the mutation, so the
    // gallery never applies an earlier confirmation to a changed registry.
    let operation = if let [condition, revision, tail @ ..] = args.as_slice()
        && condition == "if-match"
    {
        ensure!(
            revision.len() == 64 && status(&tx)?["revision"] == *revision,
            "形象状态已变化，请刷新后重新确认"
        );
        tail
    } else {
        args.as_slice()
    };
    if let [cmd, key] = operation
        && matches!(
            cmd.as_str(),
            "remove-asset" | "enable-asset" | "disable-asset" | "rollback-asset"
        )
    {
        ensure!(managed(&tx, key)?, "请使用原安装方式管理旧版形象");
    }
    match operation {
        [cmd] if cmd == "status" => {}
        [cmd, key, actor, outfit] if cmd == "wear-asset" && id(key) => {
            // Never switch memory scopes from a separate management process.
            // Refuse a stale dialog if the user switched profile or outfit meanwhile.
            ensure!(
                managed(&tx, key)? && enabled_asset(&tx, key)?,
                "素材包未启用"
            );
            let bundle = cast::get(&tx, key, 0)?;
            let child = binding(&tx, key, 0)?.context("缺少素材依赖")?;
            ensure!(enabled(&tx, &child.provider)?, "形象插件已停用");
            check(&tx, &bundle, 0)?;
            ensure!(tx.execute("UPDATE actor SET skin=? WHERE id=? AND skin=? AND id=(SELECT profile FROM active WHERE singleton=1)",
                (key,actor,outfit))?==1,"当前角色或穿戴已变化，请刷新");
        }
        [cmd, file] if cmd == "install-provider" => {
            install_provider(&tx, &read(Path::new(file), 8192)?)?
        }
        [cmd, dir, file] if cmd == "install-asset" => {
            let bundle = Bundle::read_at(Path::new(dir))?;
            install_asset(&tx, &bundle, &read(Path::new(file), 4096)?)?;
        }
        [cmd, key] if id(key) => {
            match cmd.as_str() {
                "disable-provider" | "enable-provider" => {
                    toggle(&tx, key, cmd == "enable-provider")?
                }
                "rollback-provider" => rollback(&tx, key)?,
                "remove-provider" => {
                    ensure!(
                        tx.execute("DELETE FROM appearance_provider WHERE id=?", [key])? > 0,
                        "形象插件不存在"
                    );
                    tx.execute("DELETE FROM appearance_off WHERE id=?", [key])?;
                }
                "disable-asset" => {
                    ensure!(tx.execute("INSERT OR IGNORE INTO disabled SELECT id FROM skin WHERE id=? AND slot=0",[key])?==1,"素材包未启用");
                }
                "enable-asset" => {
                    check(&tx, &cast::get(&tx, key, 0)?, 0)?;
                    tx.execute("DELETE FROM disabled WHERE id=?", [key])?;
                }
                "rollback-asset" => rollback_asset(&tx, key)?,
                "remove-asset" => {
                    ensure!(
                        tx.execute("DELETE FROM skin WHERE id=?", [key])? > 0,
                        "素材包未安装"
                    );
                    tx.execute("DELETE FROM disabled WHERE id=?", [key])?;
                }
                _ => bail!("未知形象管理命令"),
            }
        }
        _ => bail!("需要形象管理参数"),
    }
    let result = status(&tx)?;
    tx.commit()?;
    println!("{result}");
    Ok(())
}

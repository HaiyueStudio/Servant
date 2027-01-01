use super::*;
use std::{fs, path::Path};
const ID: &str = "demo.unknown";
fn fixture() -> Result<(PathBuf, serde_json::Value)> {
    let dir = std::env::temp_dir().join(format!(
        "pet-avatars-{}-{}",
        std::process::id(),
        crate::bridge::token()?
    ));
    fs::create_dir(&dir)?;
    let src = Path::new("tests/fixtures/actor");
    let dst = dir.join(ID);
    fs::create_dir(&dst)?;
    let mut m: serde_json::Value = serde_json::from_slice(&fs::read(src.join("avatar.json"))?)?;
    m["id"] = ID.into();
    m["name"] = "测试".into();
    m["pages"]
        .as_object_mut()
        .unwrap()
        .retain(|k, _| k == "idle");
    m["clips"]
        .as_object_mut()
        .unwrap()
        .retain(|k, _| matches!(k.as_str(), "idle" | "wave"));
    for f in ["idle.png", "idle.hya", "wave.hya"] {
        fs::copy(src.join(f), dst.join(f))?;
    }
    fs::write(dst.join("avatar.json"), serde_json::to_vec(&m)?)?;
    Ok((dir, m))
}
#[test]
fn preview_exact_snapshot_reinstall_rollback_and_memory() -> Result<()> {
    let (dir, mut spec) = fixture()?;
    let mut catalog = Catalog::new(Connection::open_in_memory()?, dir.clone(), "maple")?;
    let file = dir.join(ID).join("avatar.json");
    let preview = catalog.change(Op::Preview(ID.into()))?;
    assert!(preview.menu.installed.is_empty());
    assert_eq!(preview.pack.character.id, "maple");
    assert_eq!(
        preview.library.clip(crate::daily::Action::Praise).duration,
        preview.pack.wave.duration
    );
    spec["version"] = "2.0.0".into();
    fs::write(&file, serde_json::to_vec(&spec)?)?;
    let first = catalog.change(Op::Adopt)?;
    let id = first.pack.character.id;
    assert_ne!(id, ID);
    assert!(first.menu.installed[0].1.contains("1.0.0"));
    let next = catalog.change(Op::New(ID.into()))?.pack.character.id;
    assert_ne!(next, id);
    let path = dir.join("memory.sqlite3");
    let scope = crate::memory::scope(&id, "P")?;
    let mut db = crate::memory::Memory::open(&path, &scope)?;
    db.save("偏好", "晴空", None)?;
    db.feedback("习惯", Some("已保存"), &[])?;
    for isolated in [
        crate::memory::scope(&id, "Q")?,
        crate::memory::scope(&next, "P")?,
        crate::memory::scope("whale", "P")?,
    ] {
        let other = crate::memory::Memory::open(&path, &isolated)?;
        assert!(other.recent()?.is_empty() && other.lookup("习惯")?.is_none());
    }
    catalog.change(Op::Preview(ID.into()))?;
    let second = catalog.change(Op::Install)?;
    assert!(second.menu.installed[0].1.contains("2.0.0"));
    assert!(second.menu.installed[0].2);
    catalog
        .db
        .execute("UPDATE skin SET data=x'01' WHERE slot=0", [])?;
    assert_eq!(catalog.change(Op::Open)?.menu.skin, ID);
    let rolled = catalog.change(Op::Rollback(ID.into()))?;
    assert!(rolled.menu.installed[0].1.contains("1.0.0"));
    fs::remove_file(&file)?;
    assert_eq!(catalog.change(Op::Switch(id.clone()))?.menu.skin, ID);
    assert_eq!(catalog.change(Op::Remove(ID.into()))?.pack.character.id, id);
    assert_eq!(db.recent()?[0].text, "晴空");
    drop(db);
    fs::remove_dir_all(dir)?;
    Ok(())
}
#[test]
fn reject_polluted_or_misbound_resource_without_side_effects() -> Result<()> {
    let (dir, spec) = fixture()?;
    let dst = dir.join(ID);
    let mut c = Catalog::new(Connection::open_in_memory()?, dir.clone(), "whale")?;
    fs::write(dst.join("unexpected.js"), "")?;
    assert!(c.change(Op::Preview(ID.into())).is_err());
    fs::remove_file(dst.join("unexpected.js"))?;
    for (ptr, v) in [
        ("/pages/idle/image", "../idle.png"),
        ("/pages/idle/binding", "x"),
        ("/clips/wave/file", "idle.hya"),
        ("/profile", "other"),
    ] {
        let mut bad = spec.clone();
        *bad.pointer_mut(ptr).unwrap() = v.into();
        fs::write(dst.join("avatar.json"), serde_json::to_vec(&bad)?)?;
        assert!(c.change(Op::Preview(ID.into())).is_err());
    }
    for key in ["entry", "scope", "permissions", "tone"] {
        let mut bad = spec.clone();
        bad[key] = "whale".into();
        fs::write(dst.join("avatar.json"), serde_json::to_vec(&bad)?)?;
        assert!(c.change(Op::Preview(ID.into())).is_err());
    }
    assert!(c.change(Op::Install).is_err());
    let view = c.change(Op::Open)?;
    assert!(view.menu.installed.is_empty() && view.menu.skin.is_empty());
    assert_eq!(view.pack.character.id, "whale");
    fs::remove_dir_all(dir)?;
    Ok(())
}
#[test]
fn rollback_does_not_change_an_unrelated_outfit() -> Result<()> {
    let (dir, mut spec) = fixture()?;
    let mut catalog = Catalog::new(Connection::open_in_memory()?, dir.clone(), "whale")?;
    catalog.change(Op::Preview(ID.into()))?;
    catalog.change(Op::Install)?;
    spec["version"] = "1.0.1".into();
    fs::write(dir.join(ID).join("avatar.json"), serde_json::to_vec(&spec)?)?;
    catalog.change(Op::Preview(ID.into()))?;
    catalog.change(Op::Install)?;
    let before = catalog.change(Op::Switch("maple".into()))?;
    let after = catalog.change(Op::Rollback(ID.into()))?;
    assert_eq!(before.menu.skin, after.menu.skin);
    assert_eq!(after.pack.character.id, "maple");
    assert!(after.menu.installed[0].1.contains("1.0.0"));
    let current = catalog.change(Op::Switch("whale".into()))?;
    assert_eq!(current.menu.skin, ID);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
#[ignore = "requires SERVANT_AVATAR_SOURCE"]
fn validate_all_actions_and_bindings() -> Result<()> {
    for role in ["whale", "maple", "swordsman"] {
        let b = Bundle::read_at(
            &Path::new(&std::env::var("SERVANT_AVATAR_SOURCE")?)
                .join("avatars")
                .join(format!("haiyue.{role}")),
        )?;
        let (p, lib) = b.decode(roles::profile("whale", "")?)?;
        for &(k, key) in &crate::daily::SEMANTICS {
            let a = lib.sheets.get(lib.sheet(k)).unwrap_or(&p.atlas);
            let clip = lib.clip(k);
            if !lib.legacy_layout(k) {
                clip.validate_visible(a)?;
            }
            let mut frames = std::collections::BTreeSet::new();
            for i in 0..48 {
                let pose = clip.sample(i as f32 * clip.duration / 48.);
                frames.insert(pose.uv.map(f32::to_bits));
            }
            if matches!(
                key,
                "controller" | "praise" | "typing" | "celebrate" | "think" | "pat"
            ) {
                assert!(frames.len() >= 2, "{role} {key}");
            }
        }
    }
    Ok(())
}

#[test]
fn external_updates_pin_a_snapshot_and_refuse_stale_menu_writes() -> Result<()> {
    let (dir, _) = fixture()?;
    let path = dir.join("registry.db");
    let mut client = Catalog::new(Connection::open(&path)?, dir.clone(), "whale")?;
    let mut external = Connection::open(&path)?;
    let preview = client.change(Op::Preview(ID.into()))?;
    let installed = client.apply_menu(Op::Install, "whale", preview.menu.revision)?;
    let rev = installed.menu.revision;
    assert!(client.observe("whale", rev)?.is_none());
    {
        let tx = external.transaction()?;
        tx.execute("INSERT INTO disabled VALUES(?)", [ID])?;
        assert!(client.observe("whale", rev)?.is_none());
        tx.rollback()?;
    }
    assert!(client.observe("whale", rev)?.is_none());
    external.execute("INSERT INTO disabled VALUES(?)", [ID])?;
    assert!(
        client
            .apply_menu(Op::Remove(ID.into()), "whale", rev)
            .is_err()
    );
    let off = client.observe("whale", rev)?.unwrap();
    assert!(off.menu.skin.is_empty() && off.menu.installed.len() == 1);
    let active = client.apply_menu(Op::Preview(ID.into()), "whale", off.menu.revision)?;
    external.execute("DELETE FROM disabled", [])?;
    assert!(client.observe("whale", active.menu.revision)?.is_none());
    assert!(
        client
            .apply_menu(Op::Adopt, "whale", active.menu.revision)
            .is_err()
    );
    let on = client.apply_menu(Op::Cancel, "whale", active.menu.revision)?;
    assert_eq!(on.menu.skin, ID);
    assert_eq!(on.menu.profiles.len(), 2);
    external.execute("UPDATE active SET profile='maple'", [])?;
    assert!(client.observe("whale", on.menu.revision).is_err());
    assert!(
        client
            .apply_menu(Op::Refresh, "whale", on.menu.revision)
            .is_err()
    );
    external.execute("UPDATE active SET profile='whale'", [])?;
    let back = client.observe("whale", on.menu.revision)?.unwrap();
    assert_eq!(back.pack.character.id, "whale");
    assert_eq!(back.menu.skin, ID);
    assert!(client.observe("whale", back.menu.revision)?.is_none());
    drop(external);
    drop(client);
    fs::remove_dir_all(dir)?;
    Ok(())
}

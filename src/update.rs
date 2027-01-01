//! Inspect the previous release's data without performing a migration or writing to it.
use crate::{gaps::Journal, memory::Memory, wardrobe::Wardrobe};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

fn columns(db: &Connection, table: &str) -> Result<Vec<(String, String, i64, i64)>> {
    Ok(db
        .prepare("SELECT name,type,\"notnull\",pk FROM pragma_table_info(?) ORDER BY cid")?
        .query_map([table], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}
fn check(path: &Path, expected: &Connection) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    crate::wardrobe::regular(path, false)?;
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    ensure!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 0,
        "unsupported database version"
    );
    ensure!(
        db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? == "ok",
        "invalid database"
    );
    let mut tables =
        db.prepare("SELECT name,type,sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'")?;
    for entry in tables.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (name, kind, sql) = entry?;
        if kind == "table" {
            let reference = columns(expected, &name)?;
            ensure!(
                !reference.is_empty() && columns(&db, &name)? == reference,
                "incompatible database table"
            );
        } else {
            let known = expected.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=? AND type=? AND sql=?)",
                (&name, &kind, &sql),
                |r| r.get::<_, bool>(0),
            )?;
            ensure!(known, "unsupported schema object");
        }
    }
    Ok(())
}
pub fn profile() -> Result<()> {
    let dir = crate::pipe::home()?;
    if !dir.try_exists()? {
        return Ok(());
    }
    crate::wardrobe::regular(&dir, true)?;
    let ram = Path::new(":memory:");
    check(&dir.join("memory.sqlite3"), &Memory::open(ram, "whale")?.db)?;
    check(
        &dir.join("activity.sqlite3"),
        &Journal::open(ram, "whale")?.db,
    )?;
    check(&dir.join("outfits.sqlite3"), &Wardrobe::open(ram)?.db)
}

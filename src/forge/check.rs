//! Test only self-created fixtures, never production memory or user-selected files.
use super::*;
use std::{fs, path::PathBuf};

fn ready(m: &Memory, q: &str) -> Result<Review> {
    let mut job = Build::start(m, q)?;
    loop {
        if let Some(r) = job.poll(m)? {
            return Ok(r);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn unchanged(paths: &[PathBuf], before: &[Vec<u8>]) -> Result<()> {
    for (p, old) in paths.iter().zip(before) {
        ensure!(fs::read(p)? == *old)
    }
    Ok(())
}
pub fn verify() -> Result<()> {
    let scratch = std::env::temp_dir().join(format!(
        "pet-forge-check-{}-{}",
        std::process::id(),
        crate::memory::now()
    ));
    fs::create_dir(&scratch)?;
    let db = scratch.join("test.sqlite3");
    let scope = "whale/A";
    let mut m = Memory::open(&db, scope)?;
    let q = engine::ID;
    ensure!(store::active(&m)?.is_none());
    m.feedback(q, Some(""), &[])?;
    let mut late = Build::start(&m, q)?;
    m.unlearn(q)?;
    late.child.wait()?;
    ensure!(late.poll(&m).is_err() && store::active(&m)?.is_none());
    let mut cancelled = Build::start(&m, q)?;
    cancelled.stop(&m)?;
    cancelled.child.wait()?;
    ensure!(cancelled.poll(&m).is_err());
    let mut timed = Build::start(&m, q)?;
    timed.since -= Duration::from_secs(9);
    ensure!(timed.poll(&m).is_err());
    timed.stop(&m)?;
    drop(timed);
    println!("deleted=discarded cancelled=discarded deadline=stopped");
    m.feedback(q, Some(""), &[])?;
    let review = ready(&m, q)?;
    ensure!(store::active(&m)?.is_none() && review.preview.contains("日期未知"));
    review.decide(&mut m, true)?;
    ensure!(m.lookup(q)?.is_none());
    let installed = store::active(&m)?.context("install")?;
    let digest = installed.digest.clone();
    let mut paths = Vec::new();
    let mut before = Vec::new();
    for (i, (name, w, h)) in [
        ("2024-02-29.png", 20, 80),
        ("2024-02-29.png", 80, 20),
        ("2023_05_02.png", 20, 80),
        ("截图.png", 10, 12),
        ("损坏.png", 0, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = scratch.join(i.to_string());
        fs::create_dir(&dir)?;
        let p = dir.join(name);
        let bytes = if w == 0 {
            b"invalid".to_vec()
        } else {
            report::synthetic(w, h)?
        };
        fs::write(&p, &bytes)?;
        before.push(bytes);
        paths.push(p);
    }
    let mut plugin = installed.bundle.load(0)?;
    ensure!(report::files(&mut plugin, &paths, false).is_err());
    let list = report::files(&mut plugin, &paths, true)?;
    ensure!(
        list.contains("4 张已识别")
            && list.contains("日期未知")
            && list.matches("2024-02-29.png").count() == 2
            && list.contains("损坏.png")
    );
    ensure!(report::export(&paths[0], &list).is_err());
    let out = scratch.join("list.txt");
    report::export(&out, &list)?;
    ensure!(report::export(&out, "overwrite").is_err() && fs::read_to_string(&out)? == list);
    unchanged(&paths, &before)?;
    drop(m);
    for foreign in ["whale/B", "maple/A"] {
        ensure!(store::active(&Memory::open(&db, foreign)?)?.is_none());
    }
    let mut m = Memory::open(&db, scope)?;
    let restored = store::active(&m)?.context("restart")?;
    ensure!(
        restored.digest == digest
            && report::files(&mut restored.bundle.load(0)?, &paths, true)? == list
    );
    println!(
        "E04 startup=reused scopes=isolated duplicate=2 missing_date=1 broken=1 original_writes=0"
    );
    let q2 = "按月份和分辨率整理截图";
    ready(&m, q2)?.decide(&mut m, false)?;
    ensure!(store::active(&m)?.unwrap().digest == digest);
    ready(&m, q2)?.decide(&mut m, true)?;
    ensure!(store::active(&m)?.unwrap().bundle.goal() == 1);
    store::remove(&mut m, true)?;
    ensure!(store::active(&m)?.unwrap().digest == digest);
    let stale = ready(&m, q2)?;
    store::remove(&mut m, false)?;
    ensure!(stale.decide(&mut m, true).is_err());
    ensure!(store::active(&m)?.is_none() && store::prior(&m)?.is_none());
    ensure!(
        m.db.query_row("SELECT count(*) FROM forge_pending", [], |r| r
            .get::<_, i64>(0))?
            == 0
    );
    unchanged(&paths, &before)?;
    drop(m);
    for path in paths {
        fs::remove_file(&path)?;
        fs::remove_dir(path.parent().unwrap())?;
    }
    fs::remove_file(out)?;
    fs::remove_file(db)?;
    fs::remove_dir(scratch)?;
    println!(
        "PASS rejected_upgrade=preserved rollback=restored disabled=empty late_install=blocked"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::store::{Request, active};
    use std::path::Path;
    #[test]
    fn real_synthesis_all_profiles() -> Result<()> {
        for (i, q) in [
            "按日期和分辨率为截图生成归档清单",
            "按月整理截图",
            "按分辨率和日期整理截图",
            "按分辨率和月份整理截图",
        ]
        .into_iter()
        .enumerate()
        {
            let g = engine::goal(q).context("intent")?;
            ensure!(i == g as usize);
            let b = engine::build(g)?;
            b.certify(g)?;
            report::sample(&mut b.load(g)?)?;
            assert!(serde_json::to_vec(&b)?.len() <= 3500);
        }
        ensure!(engine::goal("挥手并说你好").is_none());
        Ok(())
    }
    #[test]
    fn selected_gap_tracks_only_a_verified_install() -> Result<()> {
        use crate::{gaps::Journal, tasks::Packet};
        let path = Path::new(":memory:");
        let mut j = Journal::open(path, "whale")?;
        j.configure(true, false, false)?;
        j.feedback = Some(Memory::open(path, "whale/demo")?);
        let fixture = include_str!("../../tests/fixtures/gaps.jsonl")
            .lines()
            .next()
            .unwrap()
            .replace("image.dimensions", engine::ID);
        for id in 1..=3 {
            let p =
                Packet::parse(fixture.replace("req-1", &format!("req-{id}")).as_bytes()).unwrap();
            assert_eq!(j.record(&p, 10)?, id == 3);
        }
        assert!(j.list(10)?[0].contains("建议学习"));
        let m = j.feedback.as_mut().unwrap();
        m.feedback(engine::ID, Some(""), &[])?;
        let request = Request::open(m, engine::ID)?;
        let review = Review::prepare(m, request, engine::build(0)?)?;
        assert!(j.list(10)?[0].contains("待开发"));
        review.decide(j.feedback.as_mut().unwrap(), true)?;
        assert!(j.list(10)?[0].contains("可复用"));
        let m = j.feedback.as_mut().unwrap();
        assert!(store::available(
            m,
            &m.scope,
            "按日期和分辨率为截图生成归档清单"
        ));
        assert!(!store::available(m, "maple/demo", engine::ID));
        assert!(!store::available(m, "whale/other", engine::ID));
        m.db.execute("UPDATE forge_tool SET payload=zeroblob(9000)", [])?;
        assert!(active(m).is_err());
        assert!(j.list(10)?[0].contains("建议学习"));
        store::remove(j.feedback.as_mut().unwrap(), false)?;
        assert!(j.list(10)?[0].contains("建议学习"));
        Ok(())
    }
    #[test]
    fn stale_receipts_cancellation_and_tamper() -> Result<()> {
        let mut m = Memory::open(Path::new(":memory:"), "whale/X")?;
        let q = engine::ID;
        let b = engine::build(0)?;
        let a = Request::open(&m, q)?;
        let r = Request::open(&m, q)?;
        assert!(!a.live(&m)?);
        let ok = Review::prepare(&m, r, b.clone())?;
        ok.decide(&mut m, true)?;
        let old = active(&m)?.unwrap().digest;
        let note = m.save("事项", "test", None)?;
        m.feedback(q, Some(""), &[note])?;
        let ticket = Request::open(&m, q)?;
        let x = Review::prepare(&m, ticket, b)?;
        m.forget(note)?;
        assert!(x.decide(&mut m, true).is_err());
        assert_eq!(active(&m)?.unwrap().digest, old);
        m.db.execute("UPDATE forge_tool SET payload=x'00'", [])?;
        assert!(active(&m).is_err());
        store::remove(&mut m, false)?;
        Ok(())
    }
}

use super::*;
use serde_json::Value;
use std::{
    io::Write,
    process::{Command, Stdio},
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
const CODEX: &str = "source.codex";
const STUDIO: &str = "source.studio";
fn count(db: &Connection, q: &str) -> i64 {
    db.query_row(q, [], |r| r.get(0)).unwrap()
}
fn cases() -> Vec<Value> {
    serde_json::from_str(include_str!("../tests/fixtures/h3-cases.json")).unwrap()
}
fn fixture() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA foreign_keys=ON;")?;
    data::init(&db)?;
    db.execute_batch(
        "INSERT INTO packages VALUES('p','test',1);
       INSERT INTO scopes(s,id,epoch,paused) VALUES('a','p','g',0),('b','p','g',0);",
    )?;
    Ok(db)
}
#[test]
fn seven_and_rollback() -> Result<()> {
    let mut db = fixture()?;
    let cases = cases();
    for c in &cases {
        data::apply(
            &mut db,
            "a",
            "g",
            c["request_cursor"].as_str(),
            c["result"].clone(),
        )?;
        check(&db, c)?;
    }
    let mut batch = cases[1]["result"].clone();
    batch["baseline"] = json!(true);
    data::apply(&mut db, "b", "g", None, batch.clone())?;
    ensure!(count(&db, "SELECT count(*) FROM notices WHERE s='b'") == 0);
    batch["baseline"] = json!(false);
    batch["next_cursor"] = json!("bad");
    batch["items"][0]["revision"] = json!(8);
    batch["items"][0]["state"] = json!("waiting");
    let mut bad = batch.clone();
    bad["items"].as_array_mut().unwrap().push(
        json!({"key":"bad","revision":0,"state":"bogus","title":"x","next":"y","evidence":[]}),
    );
    for v in [
        bad,
        json!({"baseline":false,"next_cursor":"x","items":[{"key":"demo-7","revision":2,"state":"unknown","title":"变更","next":"检查","evidence":["a"]}]}),
    ] {
        ensure!(data::apply(&mut db, "b", "g", Some("c2"), v).is_err());
    }
    ensure!(data::apply(&mut db, "b", "stale", Some("c2"), batch.clone()).is_err());
    ensure!(data::apply(&mut db, "b", "g", Some("wrong"), batch.clone()).is_err());
    db.execute_batch(
        "CREATE TRIGGER fail BEFORE UPDATE ON facts BEGIN SELECT RAISE(ABORT,'disk'); END;",
    )?;
    ensure!(data::apply(&mut db, "b", "g", Some("c2"), batch).is_err());
    ensure!(
        count(
            &db,
            "SELECT count(*) FROM facts JOIN scopes USING(s) WHERE s='b' AND cursor='c2' AND rev=2"
        ) == 1
    );
    Ok(())
}

// Optional independent delivery check. Never grant Codex Hook trust from a test.
#[test]
#[ignore = "requires six user-reviewed current Codex hooks and a real turn"]
fn hooks_live() -> Result<()> {
    let t = Test::new()?;
    let mut h = t.hub()?;
    h.install(&t.pkg(CODEX)?)?;
    let root = t.root.join("A");
    h.add(&root)?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='0'", 1)?;
    let mut child = Command::new("node")
        .args(["tools/hook-status.mjs", "--live"])
        .env("LOCALAPPDATA", &t.root)
        .env("PET_HOOK_PROJECT", &root)
        .spawn()?;
    let mut running = false;
    let result = loop {
        running |= count(&h.db, "SELECT count(*) FROM facts WHERE state='waiting'") > 0;
        if let Some(exit) = child.try_wait()? {
            break exit;
        }
        thread::sleep(Duration::from_millis(25));
    };
    ensure!(
        result.code() != Some(3),
        "Codex Hook review pending; no task submitted"
    );
    ensure!(result.success() && running);
    wait(&h, "SELECT count(*) FROM facts WHERE state='done'", 1)?;
    h.change(CODEX, None, true, false)
}

#[test]
#[ignore = "live Codex App Server two ephemeral turns"]
fn live_codex() -> Result<()> {
    let t = Test::new()?;
    let mut h = t.hub()?;
    h.install(&t.pkg(CODEX)?)?;
    h.add(&t.root.join("A"))?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='0'", 1)?;
    let mut child = Command::new("node")
        .arg("tools/codex-feed-live.mjs")
        .env("PET_FEED_LIVE_ROOT", &t.root)
        .env("PET_FEED_LIVE_BIN", &t.exe)
        .spawn()?;
    let mut running = false;
    let start = Instant::now();
    let exit = loop {
        running |= count(&h.db, "SELECT count(*) FROM facts WHERE state='waiting'") > 0;
        if let Some(exit) = child.try_wait()? {
            break exit;
        }
        if start.elapsed() > Duration::from_secs(110) {
            let _ = child.kill();
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(40))
    };
    ensure!(exit.success() && running);
    wait(&h, "SELECT count(*) FROM facts WHERE state='done'", 1)?;
    wait(&h, "SELECT count(*) FROM facts WHERE state='withdrawn'", 1)?;
    ensure!(count(&h.db, "SELECT count(*) FROM notices") == 0);
    println!("PASS source.codex real cards: waiting -> ended=1 interrupted=1 reminders=0");
    h.change(CODEX, None, true, false)
}
#[test]
#[ignore = "live AIStudio backend and one ephemeral model turn"]
fn live_studio() -> Result<()> {
    let t = Test::new()?;
    let mut h = t.hub()?;
    h.install(&t.pkg(STUDIO)?)?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='0'", 1)?;
    let dir = t.root.join("HaiyuePet");
    let mut m = crate::monitor::Monitor::open_at(&dir, "qa")?;
    let mut child = Command::new("node")
        .current_dir(std::env::var("PET_STUDIO_ROOT")?)
        .args(["--input-type=module", "-"])
        .env("PET_QA_PIPE", &dir)
        .env("PET_FEED_ONLY", "1")
        .env("PET_LIVE_TRIPLE", "0")
        .stdin(Stdio::from(File::open("tools/studio-live.mjs")?))
        .spawn()?;
    let start = Instant::now();
    let mut observed = std::collections::HashSet::new();
    let mut navigated = false;
    let exit = loop {
        m.enable_studio(h.studio_enabled());
        ensure!(!m.tick()?);
        for t in m.tasks.list() {
            observed.insert(t.row.state);
        }
        h.step(Some(&m), true)?;
        if !navigated && count(&h.db, "SELECT count(*) FROM facts") > 0 {
            menu(&mut h)?;
            if let Some(i) = h
                .actions
                .iter()
                .position(|a| matches!(a, menu::Action::Navigate(..)))
            {
                h.select(std::ptr::null_mut(), 1000 + i, Some(&m))?;
                navigated = true;
            }
        }
        if let Some(exit) = child.try_wait()? {
            break exit;
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(20))
    };
    println!(
        "AIStudio feed live states={observed:?} candidates={}",
        count(&h.db, "SELECT count(*) FROM notices")
    );
    ensure!(
        exit.success()
            && navigated
            && observed.contains(&crate::tasks::State::Running)
            && observed.contains(&crate::tasks::State::Blocked)
    );
    wait(&h, "SELECT count(*) FROM notices", 1)?;
    ensure!(
        count(&h.db, "SELECT count(*) FROM facts") == 1,
        "a task must survive initial turn assignment"
    );
    m.tick()?;
    h.sync_studio(Some(&m))?;
    wait(&h, "SELECT count(*) FROM notices WHERE pending", 0)?;
    wait(&h, "SELECT count(*) FROM facts WHERE state='unknown'", 1)?;
    println!(
        "PASS source.studio navigation, blocked candidate=1, disconnect retracted, no success inferred"
    );
    h.change(STUDIO, None, true, false)
}
#[test]
#[ignore = "requires staged host and source binaries"]
fn local_hooks_isolated() -> Result<()> {
    let t = Test::new()?;
    let mut h = t.hub()?;
    h.install(&t.pkg(CODEX)?)?;
    let a = t.root.join("A");
    let b = t.root.join("B");
    let sa = h.add(&a)?;
    let sb = h.add(&b)?;
    let cfg = a.join(".codex/hooks.json");
    fs::create_dir(a.join(".codex"))?;
    let before = json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo QA"}]}]}});
    fs::write(&cfg, serde_json::to_vec(&before)?)?;
    h.local_hooks(&sa, true, &t.exe)?;
    h.local_hooks(&sb, true, &t.exe)?;
    menu(&mut h)?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='0'", 2)?;
    let conf: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    ensure!(
        conf["hooks"].as_object().unwrap().len() == 6
            && conf["hooks"]["Stop"].as_array().unwrap().len() == 2
    );
    let (bin, tag) = conf["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .split_once(" --codex-hook ")
        .unwrap();
    let bin = PathBuf::from(bin.trim_matches('"'));
    for cwd in [&b, &a] {
        let mut child = Command::new(&bin)
            .args(["--codex-hook", tag])
            .env("LOCALAPPDATA", &t.root)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let value = json!({"cwd":cwd,"session_id":"QA","turn_id":"QA","hook_event_name":"UserPromptSubmit"});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&value)?)?;
        ensure!(child.wait_with_output()?.status.success());
        ensure!(count(&h.db, "SELECT count(*) FROM events") == i64::from(cwd == &a));
    }
    wait(&h, "SELECT count(*) FROM facts", 1)?;
    h.clear_project(&sa)?;
    ensure!(count(&h.db, "SELECT count(*) FROM facts") == 0 && h.workers.len() == 2);
    h.change(CODEX, None, true, false)?;
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(&cfg)?)? == before
            && !bin.exists()
            && !b.join(".codex/hooks.json").exists()
    );
    println!(
        "PASS six scoped commands, wrong project denied, copied forwarder delivered, clear retained grants, previous hooks restored and owned files removed"
    );
    Ok(())
}
#[test]
fn local_override() -> Result<()> {
    let mut db = fixture()?;
    let cases = cases();
    data::apply(&mut db, "a", "g", None, cases[0]["result"].clone())?;
    db.execute("UPDATE facts SET local='已完成',manual='私有步骤'", [])?;
    for c in &cases[1..] {
        data::apply(
            &mut db,
            "a",
            "g",
            c["request_cursor"].as_str(),
            c["result"].clone(),
        )?;
    }
    ensure!(
        count(
            &db,
            "SELECT count(*) FROM facts WHERE local='已完成' AND manual='私有步骤' AND rev=5"
        ) == 1
    );
    ensure!(count(&db, "SELECT count(*) FROM notices") == 0);
    Ok(())
}
fn check(db: &Connection, c: &Value) -> Result<()> {
    let got=db.query_row("SELECT rev,state,cursor,(SELECT count(*) FROM notices) FROM facts JOIN scopes USING(s) WHERE k='demo-7'",[],|r|Ok(json!({"revision":r.get::<_,i64>(0)?,"state":r.get::<_,String>(1)?,"cursor":r.get::<_,String>(2)?,"candidate_count":r.get::<_,i64>(3)?})))?;
    ensure!(got == c["expect"], "{} {got}", c["step"]);
    Ok(())
}
struct Test {
    root: PathBuf,
    exe: PathBuf,
}
impl Test {
    fn new() -> Result<Self> {
        let root = std::env::temp_dir().join(format!("pet-h3-{}", token()?));
        fs::create_dir(&root)?;
        for d in [
            "A",
            "A/sub",
            "A/nested",
            "A/nested/.git",
            "A2",
            "B",
            "worktree",
            "HaiyuePet",
        ] {
            fs::create_dir(root.join(d))?;
        }
        fs::write(root.join("worktree/.git"), "gitdir: fictional")?;
        Ok(Self {
            root,
            exe: std::env::current_dir()?
                .join("dist")
                .join(std::env::var("PET_FEED_EXE").unwrap_or("HaiyuePet.exe".into())),
        })
    }
    fn pkg(&self, id: &str) -> Result<Package> {
        Package::inspect(&self.exe.with_file_name("sources").join(id))
    }
    fn hub(&self) -> Result<Hub> {
        Hub::at(&self.root.join("HaiyuePet/feeds"))
    }
    fn event(&self, cwd: &str, session: &str, turn: &str, event: &str, agent: &str) -> Result<()> {
        let path = self.root.join(cwd);
        let mut child = Command::new(&self.exe)
            .arg("--codex-hook")
            .env("LOCALAPPDATA", &self.root)
            .current_dir(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let value = json!({"cwd":path,"session_id":session,"turn_id":turn,"agent_id":agent,"hook_event_name":event,"prompt":"private-qa-never-store","tool_input":"not-in-logs"});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&value)?)?;
        let out = child.wait_with_output()?;
        ensure!(out.status.success() && String::from_utf8(out.stdout)?.trim() == "{}");
        Ok(())
    }
}
impl Drop for Test {
    fn drop(&mut self) {
        if self.root.parent() == Some(std::env::temp_dir().as_path())
            && self
                .root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pet-h3-")
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
fn wait(h: &Hub, q: &str, n: i64) -> Result<()> {
    let start = Instant::now();
    while count(&h.db, q) != n {
        ensure!(
            start.elapsed() < Duration::from_secs(9),
            "timeout {q}, actual {}, stale {}, events {}",
            count(&h.db, q),
            count(&h.db, "SELECT count(*) FROM scopes WHERE stale"),
            count(&h.db, "SELECT count(*) FROM events")
        );
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}
fn menu(h: &mut Hub) -> Result<()> {
    unsafe {
        let m = CreatePopupMenu();
        let result = h.menu(m);
        DestroyMenu(m);
        result?;
    }
    ensure!(!h.actions.is_empty());
    Ok(())
}
#[test]
#[ignore = "requires staged source binaries"]
fn external() -> Result<()> {
    let t = Test::new()?;
    let dir = t.root.join("external");
    t.pkg("example.review")?.stage(&dir)?;
    let f = dir.join("plugin.json");
    let mut v: Value = serde_json::from_slice(&fs::read(&f)?)?;
    v["id"] = json!(format!("external.qa-{}", &token()?[..8]));
    v["permissions"] = json!(["codex.progress.read"]);
    fs::write(&f, serde_json::to_vec(&v)?)?;
    ensure!(Package::inspect(&dir).is_err());
    v["permissions"] = json!([]);
    fs::write(&f, serde_json::to_vec(&v)?)?;
    let p = Package::inspect(&dir)?;
    let mut h = t.hub()?;
    h.install(&p)?;
    for c in cases() {
        if c["restart"] == true {
            drop(h);
            h = t.hub()?;
        }
        wait(
            &h,
            &format!(
                "SELECT count(*) FROM scopes WHERE cursor='{}'",
                c["expect"]["cursor"].as_str().unwrap()
            ),
            1,
        )?;
        check(&h.db, &c)?;
        menu(&mut h)?;
        println!("{} {}", c["step"], c["expect"]);
        if c["expect"]["cursor"] == "c2" {
            ensure!(data::take(&mut h.db, true)?.is_none());
            let notice = data::take(&mut h.db, false)?.context("no notice")?;
            let mut bubble = crate::presentation::Bubble::new(std::ptr::null_mut())?;
            bubble.cheer(&notice);
            ensure!(bubble.showing() && bubble.text() == notice);
            bubble.hide();
            ensure!(data::take(&mut h.db, false)?.is_none());
            println!("PASS native popup + bubble, quiet and repeated display suppressed");
        }
    }
    h.change(&p.id, None, false, false)?;
    let path = pkg::dir(h.path.parent().unwrap(), &p.digest)?.join("example-feed.exe");
    fs::write(&path, b"MZ-tampered")?;
    ensure!(pkg::installed(&h.path, &p.id, &p.digest).is_err());
    h.change(&p.id, None, true, false)?;
    ensure!(count(&h.db, "SELECT count(*) FROM facts") == 0 && !path.exists());
    println!("PASS unknown vendor, permission rejection, tamper rejection and uninstall");
    Ok(())
}
#[test]
#[ignore = "requires staged host and source binaries"]
fn boundary() -> Result<()> {
    let t = Test::new()?;
    let mut h = t.hub()?;
    h.install(&t.pkg(CODEX)?)?;
    ensure!(h.workers.is_empty());
    menu(&mut h)?;
    let start = "UserPromptSubmit";
    t.event("A", "none", "1", start, "")?;
    let a = h.add(&t.root.join("A"))?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='0'", 1)?;
    let old_epoch: String =
        h.db.query_row("SELECT epoch FROM scopes WHERE s=?", [&a], |r| r.get(0))?;
    h.db.execute("UPDATE packages SET digest='previous-build'", [])?;
    h.replace_bundled(&t.pkg(CODEX)?)?;
    wait(
        &h,
        "SELECT count(*) FROM scopes WHERE cursor='0' AND NOT stale",
        1,
    )?;
    assert!(scope::grant(&h.db, &a, &old_epoch, CODEX).is_err());
    ensure!(h.add(&t.root.join("A/sub")).is_err());
    let link = t.root.join("A/junction");
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            "New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_OUT | Out-Null",
        ])
        .env("TEST_LINK", &link)
        .env("TEST_OUT", t.root.join("B"))
        .status()?;
    ensure!(status.success() && link.exists());
    for d in ["B", "A2", "A/nested", "worktree", "A/junction"] {
        t.event(d, "denied-only-canary", "1", start, "")?;
    }
    ensure!(count(&h.db, "SELECT count(*) FROM events") == 0);
    println!("PASS no projects, B/A2/nested/worktree/junction denied");
    let b = h.add(&t.root.join("B"))?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='0'", 2)?;
    for d in ["A/sub", "B"] {
        t.event(d, "same-session", "1", start, "")?;
    }
    t.event("A", "same-session", "1", "PermissionRequest", "")?;
    t.event("A", "same-session", "1", "PermissionRequest", "")?;
    t.event("A", "same-session", "1", start, "child")?;
    t.event("A", "same-session", "1", "Stop", "child")?;
    wait(&h, "SELECT count(*) FROM facts", 3)?;
    wait(&h, "SELECT count(*) FROM facts WHERE state='done'", 1)?;
    wait(&h, "SELECT count(*) FROM notices WHERE pending", 1)?;
    ensure!(count(&h.db, "SELECT count(*) FROM facts WHERE state='waiting'") == 1);
    let (k, epoch, cursor): (String, String, String) = h.db.query_row(
        "SELECT k,epoch,cursor FROM scopes JOIN facts USING(s) WHERE state='actionable'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    menu(&mut h)?;
    h.card(&a, &k, "独立保存")?;
    h.card(&a, &k, "稍后 10 分钟")?;
    ensure!(data::take(&mut h.db, false)?.is_none());
    h.change(CODEX, Some(&a), true, false)?;
    ensure!(
        data::apply(
            &mut h.db,
            &a,
            &epoch,
            Some(&cursor),
            cases()[1]["result"].clone()
        )
        .is_err()
    );
    t.event("A", "same-session", "1", "Stop", "")?;
    drop(h);
    h = t.hub()?;
    wait(&h, "SELECT count(*) FROM scopes WHERE NOT stale", 1)?;
    ensure!(
        count(&h.db, "SELECT count(*) FROM facts") == 1
            && count(&h.db, "SELECT count(*) FROM notices") == 0
            && count(&h.db, "SELECT count(*) FROM saved") == 1
    );
    let fresh = h.add(&t.root.join("A"))?;
    ensure!(fresh != a);
    t.event("A", "same-session", "1", "PermissionRequest", "")?;
    ensure!(count(&h.db, "SELECT count(*) FROM events") == 1);
    println!(
        "PASS two scopes, approval dedup, child isolation, snooze, revoke pending, late response, restart, independent saved copy"
    );
    h.change(CODEX, Some(&b), false, false)?;
    t.event("B", "paused", "2", start, "")?;
    h.change(CODEX, Some(&b), false, true)?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='0'", 2)?;
    t.event("B", "paused", "2", "Stop", "")?;
    ensure!(count(&h.db, "SELECT count(*) FROM events") == 0);
    t.event("B", "same-session", "2", start, "")?;
    t.event("B", "same-session", "2", "PermissionRequest", "")?;
    wait(&h, "SELECT count(*) FROM notices WHERE pending", 1)?;
    t.event("B", "same-session", "3", start, "")?;
    t.event("B", "same-session", "2", "Stop", "")?;
    wait(&h, "SELECT count(*) FROM notices WHERE pending", 0)?;
    ensure!(count(&h.db, "SELECT count(*) FROM facts WHERE state='waiting'") == 1);
    fs::rename(t.root.join("A"), t.root.join("older"))?;
    fs::create_dir(t.root.join("A"))?;
    t.event("A", "new-project", "1", start, "")?;
    wait(&h, "SELECT count(*) FROM scopes WHERE stale", 1)?;
    h.db.execute("UPDATE scopes SET owner='another-account' WHERE s=?", [&b])?;
    t.event("B", "new-owner", "1", start, "")?;
    ensure!(count(&h.db, "SELECT count(*) FROM events") == 1);
    let bytes = fs::read(&h.path)?;
    for needle in [
        "private-qa-never-store",
        "denied-only-canary",
        "same-session",
        "not-in-logs",
    ] {
        ensure!(!bytes.windows(needle.len()).any(|v| v == needle.as_bytes()))
    }
    h.change(CODEX, None, true, false)?;
    ensure!(h.workers.is_empty() && count(&h.db, "SELECT count(*) FROM events") == 0);
    println!(
        "PASS pause/resume, old turn, replacement, owner change, no raw event text/ids, uninstall"
    );
    Ok(())
}

#[test]
#[ignore = "two real, local unprivileged package versions"]
fn upgrade_feed() -> Result<()> {
    let t = Test::new()?;
    let mut h = t.hub()?;
    let p = t.pkg("example.review")?;
    h.install(&p)?;
    wait(&h, "SELECT count(*) FROM scopes WHERE cursor='c2'", 1)?;
    h.db.execute("UPDATE facts SET manual='保留人工修改'", [])?;
    let next = t.root.join("next");
    p.stage(&next)?;
    let mut v = p.m.clone();
    v["version"] = json!("1.2.0");
    fs::write(next.join("plugin.json"), serde_json::to_vec(&v)?)?;
    let start = |hub: &mut Hub| -> Result<()> {
        hub.upgrade(Package::inspect(&next)?)?;
        let at = Instant::now();
        while hub.upgrade.is_some() {
            ensure!(at.elapsed() < Duration::from_secs(12));
            hub.maintain()?;
            thread::sleep(Duration::from_millis(25));
        }
        ensure!(
            count(&hub.db, "SELECT count(*) FROM feed_prior") == 1
                && count(&hub.db, "SELECT count(*) FROM scopes WHERE paused") == 1
        );
        Ok(())
    };
    start(&mut h)?;
    ensure!(
        count(
            &h.db,
            "SELECT count(*) FROM facts WHERE manual='保留人工修改'"
        ) == 2
    );
    h.db.execute(
        "UPDATE facts SET manual='另一份修改' WHERE s IN (SELECT s FROM scopes WHERE NOT paused)",
        [],
    )?;
    menu(&mut h)?;
    h.restore(&p.id, false)?;
    ensure!(
        count(
            &h.db,
            "SELECT count(*) FROM facts WHERE manual='另一份修改'"
        ) == 1
    );
    ensure!(data::take(&mut h.db, true)?.is_none());
    ensure!(count(&h.db, "SELECT count(*) FROM notices WHERE pending") == 1);
    start(&mut h)?;
    // Neither network outages nor historical unclassified failures quarantine a build.
    let live = h.db.query_row(
        "SELECT s,id,epoch,digest FROM scopes JOIN packages USING(id) WHERE NOT paused",
        [],
        |r| {
            Ok(Job {
                s: r.get(0)?,
                id: r.get(1)?,
                epoch: r.get(2)?,
                digest: r.get(3)?,
            })
        },
    )?;
    for _ in 0..3 {
        live.failed(
            &mut h.db,
            &crate::bridge::Fault::Rpc(-32002, "offline".into()).into(),
        )?;
        h.maintain()?;
    }
    assert_eq!(count(&h.db, "SELECT count(*) FROM feed_files WHERE bad"), 0);
    assert_eq!(
        h.db.query_row("SELECT digest FROM packages", [], |r| r.get::<_, String>(0))?,
        live.digest
    );
    let digest = Package::inspect(&next)?.digest;
    h.change(&p.id, None, false, false)?;
    let bin = pkg::dir(h.path.parent().unwrap(), &digest)?.join("example-feed.exe");
    fs::write(&bin, b"MZ corrupt")?;
    h.change(&p.id, None, false, true)?;
    let now = Instant::now();
    while count(&h.db, "SELECT count(*) FROM feed_prior") > 0 {
        h.maintain()?;
        ensure!(now.elapsed() < Duration::from_secs(22));
        thread::sleep(Duration::from_millis(120))
    }
    ensure!(
        h.version_note.contains("隔离")
            && count(&h.db, "SELECT count(*) FROM feed_files WHERE bad") == 1
    );
    ensure!(
        count(
            &h.db,
            "SELECT count(*) FROM facts WHERE manual='另一份修改'"
        ) == 1
    );
    wait(&h, "SELECT count(*) FROM scopes WHERE stale=0", 1)?;
    h.change(&p.id, None, true, false)?;
    ensure!(!bin.exists());
    println!(
        "PASS source upgrade, manual edit preserved, cursor and facts restored, three startup faults isolated, no stale notification, both packages removed"
    );
    Ok(())
}

fn ready_job() -> Result<(Connection, Job)> {
    let mut db = fixture()?;
    db.execute(
        "UPDATE scopes SET root='',identity='',owner=?",
        [pipe::sid()?],
    )?;
    db.execute(
        "INSERT INTO feed_prior(id,archived,digest) VALUES('p','b','old')",
        [],
    )?;
    for c in &cases()[..2] {
        data::apply(
            &mut db,
            "a",
            "g",
            c["request_cursor"].as_str(),
            c["result"].clone(),
        )?;
    }
    Ok((
        db,
        Job {
            s: "a".into(),
            id: "p".into(),
            epoch: "g".into(),
            digest: "test".into(),
        },
    ))
}
#[test]
fn recovery_delivery() -> Result<()> {
    for (mode, want) in [
        ("empty", true),
        ("same", true),
        ("done", false),
        ("withdrawn", false),
        ("revoked", false),
        ("shown", false),
        ("local", false),
    ] {
        let (mut db, job) = ready_job()?;
        assert_eq!(
            data::take(&mut db, mode != "shown")?.is_some(),
            mode == "shown"
        );
        job.failed(
            &mut db,
            &crate::bridge::Fault::Rpc(-32002, "offline".into()).into(),
        )?;
        assert!(data::take(&mut db, false)?.is_none());
        let mut v = cases()[2]["result"].clone();
        match mode {
            "empty" => v["items"] = json!([]),
            "revoked" => {
                db.execute("DELETE FROM scopes WHERE s='a'", [])?;
            }
            "local" => {
                db.execute("UPDATE facts SET local='忽略'", [])?;
            }
            "done" | "withdrawn" => {
                v["items"][0]["revision"] = json!(3);
                v["items"][0]["state"] = json!(mode);
            }
            _ => {}
        }
        assert_eq!(
            data::apply(&mut db, "a", "g", Some("c2"), v).is_ok(),
            mode != "revoked"
        );
        assert_eq!(data::take(&mut db, false)?.is_some(), want, "{mode}");
        assert!(data::take(&mut db, false)?.is_none());
    }
    Ok(())
}
#[test]
fn recovery_snooze_generation() -> Result<()> {
    let (mut db, _) = ready_job()?;
    db.execute("UPDATE facts SET snooze=unixepoch()+600", [])?;
    let mut waiting = cases()[3]["result"].clone();
    waiting["items"][0]["state"] = json!("waiting");
    data::apply(&mut db, "a", "g", Some("c2"), waiting)?;
    data::apply(&mut db, "a", "g", Some("c4"), cases()[5]["result"].clone())?;
    assert!(data::take(&mut db, false)?.is_some());
    Ok(())
}
#[test]
fn recovery_offline() -> Result<()> {
    let (mut db, job) = ready_job()?;
    for _ in 0..3 {
        job.failed(
            &mut db,
            &crate::bridge::Fault::Rpc(-32002, "offline".into()).into(),
        )?;
    }
    assert_eq!(count(&db, "SELECT failures FROM feed_prior"), 0);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM scopes JOIN packages USING(id) WHERE stale AND cursor='c2' AND digest='test'"
        ),
        1
    );
    Ok(())
}

#[test]
fn recovery_cursor_expired() -> Result<()> {
    use crate::bridge::Fault;
    for fail in [false, true] {
        let (mut db, job) = ready_job()?;
        db.execute("UPDATE scopes SET cursor='c7' WHERE s='a'", [])?;
        let mut requests = vec![];
        let res = job.sync(&mut db, &pipe::sid()?, |_, cursor| {
            requests.push(json!(cursor));
            if cursor.is_some() || fail {
                return Err(Fault::Rpc(-32003, "expired".into()).into());
            }
            let mut item = cases()[1]["result"]["items"][0].clone();
            item["key"] = json!("historical");
            Ok(vec![
                json!({"baseline":true,"next_cursor":"c9","items":[item]}),
            ])
        });
        assert_eq!(requests, vec![json!("c7"), json!(null)]);
        if fail {
            assert!(!job.failed(&mut db, &res.unwrap_err())?);
            assert!(
                job.sync(&mut db, &pipe::sid()?, |_, _| panic!("retried"))
                    .is_err()
            );
        } else {
            res?;
            assert_eq!(
                count(
                    &db,
                    "SELECT count(*) FROM scopes WHERE cursor='c9' AND NOT stale"
                ),
                1
            );
            assert_eq!(count(&db, "SELECT count(*) FROM notices WHERE pending"), 0);
        }
        assert!(data::take(&mut db, false)?.is_none());
        assert_eq!(count(&db, "SELECT failures FROM feed_prior"), 0);
    }
    Ok(())
}
#[test]
fn recovery_authorization_and_late_error() -> Result<()> {
    let (mut db, job) = ready_job()?;
    assert!(!job.failed(
        &mut db,
        &crate::bridge::Fault::Rpc(-32001, "auth".into()).into()
    )?);
    assert_eq!(
        count(&db, "SELECT count(*) FROM feed_health WHERE stopped"),
        1
    );
    db.execute("UPDATE scopes SET epoch='new',stale=0", [])?;
    assert!(!job.failed(&mut db, &crate::bridge::Fault::Exited.into())?);
    assert_eq!(count(&db, "SELECT count(*) FROM scopes WHERE stale"), 0);
    assert_eq!(count(&db, "SELECT failures FROM feed_prior"), 0);
    Ok(())
}

#[test]
fn snapshot_boundary_and_restart() -> Result<()> {
    for size in [255, 256, 257, 513] {
        let mut db = fixture()?;
        db.execute(
            "UPDATE scopes SET root='',identity='',owner=?",
            [pipe::sid()?],
        )?;
        let job = Job {
            s: "a".into(),
            id: "p".into(),
            epoch: "g".into(),
            digest: "test".into(),
        };
        for n in 0..size {
            scope::record(&db, "a", &format!("{n:032x}"), "", "approval")?;
        }
        let m = json!({"permissions":["progress"]});
        let mut interrupted = size > 256;
        let mut added = false;
        let mut poll = |db: &Connection, cursor: Option<&str>| {
            pages::fetch(db, &job, &m, cursor, |p| {
                let events = p["events"].as_array().unwrap();
                if !added {
                    scope::record(db, "a", &format!("{size:032x}"), "", "approval")?;
                    added = true;
                } else if interrupted {
                    interrupted = false;
                    anyhow::bail!("page two stopped");
                }
                let items=events.iter().map(|e|json!({"key":e["key"],"revision":e["n"],"state":"actionable","title":"t","next":"n","evidence":["test"]})).collect::<Vec<_>>();
                Ok(
                    json!({"baseline":cursor.is_none(),"next_cursor":events.last().unwrap()["n"].to_string(),"items":items}),
                )
            })
        };
        if size > 256 {
            assert!(job.sync(&mut db, &pipe::sid()?, &mut poll).is_err());
            assert_eq!(count(&db, "SELECT count(*) FROM facts"), 0);
            assert_eq!(
                count(&db, "SELECT count(*) FROM scopes WHERE cursor IS NOT NULL"),
                0
            );
        }
        job.sync(&mut db, &pipe::sid()?, &mut poll)?;
        assert_eq!(count(&db, "SELECT count(*) FROM facts"), size);
        assert!(data::take(&mut db, false)?.is_none());
        job.sync(&mut db, &pipe::sid()?, &mut poll)?;
        assert!(data::take(&mut db, false)?.is_some());
        assert!(data::take(&mut db, false)?.is_none());
    }
    Ok(())
}

#[test]
fn snapshot_external_contract() -> Result<()> {
    let m = json!({"snapshot_pages":true});
    for changed in [false, true] {
        let result = pages::external(&m, None, |request| {
            let page = request["page"].as_i64().unwrap();
            assert_eq!(
                request["snapshot"],
                if page == 0 { Value::Null } else { json!("s1") }
            );
            let mut item = cases()[1]["result"]["items"][0].clone();
            item["key"] = json!(format!("item-{page}"));
            Ok(
                json!({"page":page,"more":page==0,"snapshot":if changed && page>0 {"s2"}else{"s1"},"items":[item],"baseline":true,"next_cursor":"watermark"}),
            )
        });
        if changed {
            assert!(result.is_err());
            continue;
        }
        let mut db = fixture()?;
        data::apply_pages(&mut db, "a", "g", None, result?)?;
        assert_eq!(count(&db, "SELECT count(*) FROM facts"), 2);
        assert_eq!(count(&db, "SELECT count(*) FROM notices"), 0);
    }
    let mut db = fixture()?;
    let v = json!({"baseline":true,"next_cursor":"x","items":vec![cases()[0]["result"]["items"][0].clone();257]});
    assert!(
        data::apply(&mut db, "a", "g", None, v)
            .unwrap_err()
            .to_string()
            .contains("256")
    );
    Ok(())
}

#[test]
#[ignore = "requires packaged AppContainer sample"]
fn paged_package() -> Result<()> {
    let t = Test::new()?;
    let mut h = t.hub()?;
    let dir = t.root.join("paged");
    let source = t.pkg("example.review")?;
    source.stage(&dir)?;
    let mut m = source.m.clone();
    m["id"] = json!(format!("external.qa-{}", &token()?[..8]));
    m["snapshot_pages"] = json!(true);
    fs::write(dir.join("plugin.json"), serde_json::to_vec(&m)?)?;
    let p = Package::inspect(&dir)?;
    h.install(&p)?;
    wait(
        &h,
        "SELECT count(*) FROM scopes WHERE cursor='live' AND NOT stale",
        1,
    )?;
    assert_eq!(count(&h.db, "SELECT count(*) FROM facts"), 514);
    menu(&mut h)?;
    let page = h
        .actions
        .iter()
        .position(|a| matches!(a,menu::Action::Browse(v) if v.page==1))
        .context("no second page")?;
    let first = h
        .actions
        .iter()
        .filter_map(|a| {
            if let menu::Action::Edit(_, k) = a {
                Some(k.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(first.len(), 24);
    h.select(std::ptr::null_mut(), 1000 + page, None)?;
    menu(&mut h)?;
    assert!(
        h.actions
            .iter()
            .any(|a| matches!(a,menu::Action::Edit(_,k) if !first.contains(k)))
    );
    assert_eq!(
        count(
            &h.db,
            "SELECT count(*) FROM feed_health WHERE gap AND NOT stopped"
        ),
        1
    );
    assert_eq!(count(&h.db, "SELECT count(*) FROM notices"), 1);
    assert!(
        data::take(&mut h.db, false)?
            .unwrap()
            .contains("New approval")
    );
    assert!(data::take(&mut h.db, false)?.is_none());
    h.change(&p.id, None, true, false)?;
    Ok(())
}

#[test]
fn migrate_unattributed_failures_only_once() -> Result<()> {
    let (db, _) = ready_job()?;
    db.execute_batch("DROP TABLE feed_health; UPDATE feed_prior SET failures=3")?;
    data::init(&db)?;
    assert_eq!(count(&db, "SELECT failures FROM feed_prior"), 0);
    db.execute("UPDATE feed_prior SET failures=1", [])?;
    data::init(&db)?;
    assert_eq!(count(&db, "SELECT failures FROM feed_prior"), 1);
    assert_eq!(count(&db, "SELECT count(*) FROM notices WHERE pending"), 1);
    Ok(())
}

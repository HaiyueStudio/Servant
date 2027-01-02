//! Bounded, atomic baseline reads. Never keep a SQLite transaction open during RPC.
use super::*;
use serde_json::Value;
const MAX_PAGES: usize = 128;
const SIZE: usize = 256;

pub(super) fn external(
    m: &Value,
    cursor: Option<&str>,
    mut call: impl FnMut(Value) -> Result<Value>,
) -> Result<Vec<Value>> {
    if cursor.is_some() || m["snapshot_pages"] != true {
        return Ok(vec![call(json!({"cursor":cursor}))?]);
    }
    let mut snapshot = Value::Null;
    let mut pages = vec![];
    let mut watermark = Value::Null;
    for page in 0..MAX_PAGES {
        let mut v = call(json!({"cursor":null,"snapshot":snapshot,"page":page}))?;
        let o = v.as_object_mut().context("缺少基线页")?;
        let id = o.remove("snapshot").context("缺少快照编号")?;
        ensure!(
            o.remove("page") == Some(json!(page))
                && id.as_str().is_some_and(|s| data::plain(s, 128)),
            "基线页号无效"
        );
        let more = o
            .remove("more")
            .and_then(|v| v.as_bool())
            .context("缺少分页结束标记")?;
        if page == 0 {
            snapshot = id.clone();
            watermark = v["next_cursor"].clone();
        }
        ensure!(
            id == snapshot && v["next_cursor"] == watermark && v["baseline"] == true,
            "基线快照已变更"
        );
        ensure!(
            v["items"]
                .as_array()
                .is_some_and(|r| r.len() <= SIZE && (!more || !r.is_empty())),
            "无效基线页"
        );
        pages.push(v);
        if !more {
            return Ok(pages);
        }
    }
    anyhow::bail!("基线超过 128 页，请缩小授权范围")
}

pub(super) fn fetch(
    db: &Connection,
    job: &Job,
    m: &Value,
    cursor: Option<&str>,
    mut call: impl FnMut(Value) -> Result<Value>,
) -> Result<Vec<Value>> {
    if m["permissions"] == json!([]) {
        return external(m, cursor, call);
    }
    let start = cursor.unwrap_or("0").parse::<i64>()?;
    ensure!(start >= 0);
    // Keep the initial high-water mark over provider/worker restarts. Replacements
    // get a fresh event number, so they are picked up in the following delta.
    let end = if cursor.is_none() {
        db.execute("INSERT OR IGNORE INTO feed_watermarks(s,epoch,n) SELECT s,epoch,coalesce((SELECT max(n) FROM events WHERE s=?1),0) FROM scopes WHERE s=?1 AND epoch=?2 AND NOT paused",[&job.s,&job.epoch])?;
        db.query_row(
            "SELECT n FROM feed_watermarks WHERE s=? AND epoch=?",
            [&job.s, &job.epoch],
            |r| r.get::<_, i64>(0),
        )?
    } else {
        i64::MAX
    };
    let limit = if cursor.is_some() {
        SIZE
    } else {
        MAX_PAGES * SIZE + 1
    };
    let events=db.prepare("SELECT n,k,stage FROM events WHERE s=? AND n>? AND n<=? ORDER BY n LIMIT ?")?
        .query_map(params![job.s,start,end,limit as i64],|r|Ok(json!({"n":r.get::<_,i64>(0)?,"key":r.get::<_,String>(1)?,"stage":r.get::<_,String>(2)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(events.len() <= MAX_PAGES * SIZE, "基线超过 32768 项");
    let mut pages = vec![];
    for index in 0..events.len().div_ceil(SIZE).max(1) {
        let chunk = &events[index * SIZE..((index + 1) * SIZE).min(events.len())];
        let mut v = call(json!({"cursor":cursor,"events":chunk}))?;
        let rows = v["items"].as_array().context("进度页缺少记录")?;
        ensure!(
            rows.len() == chunk.len()
                && rows
                    .iter()
                    .zip(chunk)
                    .all(|(r, e)| r["key"] == e["key"] && r["revision"] == e["n"]),
            "进度记录不匹配"
        );
        ensure!(
            v["next_cursor"]
                == chunk
                    .last()
                    .and_then(|e| e["n"].as_i64())
                    .unwrap_or(start)
                    .to_string()
        );
        if cursor.is_none() {
            v["next_cursor"] = json!(end.to_string());
        }
        pages.push(v);
    }
    Ok(pages)
}

//! A separate one-shot reply avoids taking the foreground busy slot or
//! invalidating a pending tool invocation. All DB work stays on the Cordis worker.
use super::{Endpoint, Host, Screen, Work};
use anyhow::Result;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

type Snapshot = (Instant, Result<Option<Box<Screen>>>);
const INTERVAL: Duration = Duration::from_millis(650);

#[derive(Clone)]
pub struct Query {
    actor: String,
    revision: i64,
    reply: mpsc::SyncSender<Snapshot>,
}
impl Query {
    pub(super) fn run(self, catalog: &Endpoint) {
        let result = catalog
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("形象库已停止"))
            .and_then(|mut db| db.observe(&self.actor, self.revision));
        let _ = self.reply.try_send((Instant::now(), result));
    }
}
pub(super) struct Watch {
    next: Instant,
    pending: Option<mpsc::Receiver<Snapshot>>,
    warned: bool,
}
impl Watch {
    pub(super) fn new() -> Self {
        Self {
            next: Instant::now() + INTERVAL,
            pending: None,
            warned: false,
        }
    }
    pub(super) fn discard(&mut self) {
        self.pending = None;
        self.next = Instant::now() + INTERVAL;
    }
}

impl Host {
    pub fn gallery(&mut self, actor: &str, revision: i64, allow: bool) -> Option<Box<Screen>> {
        if !allow {
            if self.gallery.pending.is_some() {
                self.gallery.discard();
            }
            return None;
        }
        if self.busy {
            return None;
        }
        let watch = &mut self.gallery;
        if let Some(response) = watch.pending.as_ref() {
            let result = match response.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(_) => Err(anyhow::anyhow!("形象服务没有响应")),
                // E.g. the user was viewing a modal menu. Recheck the live
                // registry rather than applying a stale queued outfit on return.
                Ok((at, _)) if at.elapsed() > INTERVAL => {
                    watch.pending = None;
                    watch.next = Instant::now();
                    return None;
                }
                Ok((_, v)) => v,
            };
            watch.pending = None;
            match result {
                Ok(screen) => {
                    watch.warned = false;
                    return screen
                        .filter(|s| s.pack.character.id == actor && s.menu.preview.is_none());
                }
                Err(e) => {
                    if !watch.warned {
                        eprintln!("暂缓自动刷新形象 · {e}");
                    }
                    watch.warned = true;
                    watch.next = Instant::now() + Duration::from_secs(2);
                    return None;
                }
            }
        }
        if Instant::now() >= watch.next {
            watch.next = Instant::now() + INTERVAL;
            // A cancelled read may still be queued after its receiver was
            // dropped. Only this UI thread produces work. Reserve the last
            // slot for a foreground request even during rapid preview changes.
            let tx = self.tx.as_ref()?;
            if tx.capacity() < 2 {
                return None;
            }
            let (reply, rx) = mpsc::sync_channel(1);
            let task = Work::Observe(Query {
                actor: actor.into(),
                revision,
                reply,
            });
            if tx.try_send((self.epoch, task)).is_ok() {
                watch.pending = Some(rx);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cast::{Catalog, Op},
        runtime::View,
    };
    use anyhow::ensure;
    use rusqlite::Connection;
    use std::{fs, thread};

    #[test]
    fn even_a_stalled_worker_has_room_for_the_next_foreground_operation() -> Result<()> {
        let (tx, mut pending) = tokio::sync::mpsc::channel(2);
        let (_, rx) = mpsc::sync_channel(1);
        let mut host = Host {
            tx: Some(tx),
            rx,
            thread: None,
            epoch: 0,
            busy: false,
            cancel: None,
            gallery: Watch::new(),
        };
        for _ in 0..100 {
            host.gallery.next = Instant::now();
            assert!(host.gallery("maple", 1, true).is_none());
            assert!(host.gallery("maple", 1, false).is_none());
            assert!(!host.busy);
        }
        host.avatar(Op::Refresh, "maple", 1)?;
        assert!(matches!(pending.try_recv(), Ok((_, Work::Observe(_)))));
        assert!(matches!(
            pending.try_recv(),
            Ok((
                _,
                Work::Avatar {
                    op: Op::Refresh,
                    ..
                }
            ))
        ));
        Ok(())
    }

    #[test]
    fn background_read_yields_to_manual_work_and_never_changes_actor() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("servant-gallery-{}", crate::bridge::token()?));
        fs::create_dir(&dir)?;
        let path = dir.join("catalog.sqlite3");
        let (mut host, first) = Host::start(Catalog::new(
            Connection::open(&path)?,
            dir.clone(),
            "whale",
        )?)?;
        let writer = Connection::open(&path)?;
        let rev = first.menu.revision;
        writer.execute("UPDATE actor SET name='fixture' WHERE id='whale'", [])?;
        host.gallery.next = Instant::now();
        assert!(host.gallery("whale", rev, true).is_none());
        assert!(!host.busy && host.gallery.pending.is_some());
        // A user may open a local preview between request and result.
        assert!(host.gallery("whale", rev, false).is_none());
        assert!(host.gallery.pending.is_none());
        host.gallery.next = Instant::now();
        assert!(host.gallery("whale", rev, true).is_none());
        host.avatar(Op::Refresh, "whale", rev)?;
        assert!(host.busy && host.gallery.pending.is_none());
        let start = Instant::now();
        let updated = loop {
            if let Some(reply) = host.poll() {
                let View::Avatar(screen) = reply? else {
                    anyhow::bail!("wrong reply")
                };
                break screen;
            }
            ensure!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(4));
        };
        assert_ne!(updated.menu.revision, rev);
        assert_eq!(updated.pack.character.id, "whale");
        let current = updated.menu.revision;
        writer.execute("UPDATE actor SET name='example' WHERE id='maple'", [])?;
        host.gallery.next = Instant::now();
        let screen = loop {
            assert!(!host.busy && host.poll().is_none());
            if let Some(screen) = host.gallery("whale", current, true) {
                break screen;
            }
            ensure!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(4));
        };
        assert_eq!(screen.pack.character.id, "whale");
        assert!(
            screen
                .menu
                .profiles
                .contains(&("maple".into(), "example".into()))
        );
        assert!(!host.busy && host.gallery.pending.is_none());
        drop(host);
        drop(writer);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}

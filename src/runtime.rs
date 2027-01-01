//! Cordis owns subscriptions and dependencies. Never pass HWNDs to the worker.
use crate::{
    cast::{Catalog, Op, Screen},
    plugins,
};
use anyhow::{Context as _, Result, ensure};
use cordis::{
    Context, Event, FiberState, InjectSpec, Plugin, PreparedPlugin, Routing, Service,
    event::observer_sync,
};
use std::{
    convert::Infallible,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

mod gallery;
#[derive(Clone)]
pub enum Work {
    Observe(gallery::Query),
    Native(crate::capability::Change),
    Open,
    Avatar {
        op: Op,
        actor: String,
        revision: i64,
    },
    Wasm(plugins::Job),
}
pub enum View {
    Avatar(Box<Screen>),
    Action(u8),
    Native(crate::capability::State),
}
struct Request;
impl Event for Request {
    const NAME: &'static str = "pet.ui.request";
    type Args = (u64, Work);
    type Output = ();
}
type Reply = (u64, Result<View>);
struct Endpoint(Mutex<Catalog>);
impl Service for Endpoint {
    const NAME: &'static str = "pet.avatar.catalog";
}
struct Adapter;
impl Plugin for Adapter {
    type Config = mpsc::SyncSender<Reply>;
    type Input = Self::Config;
    type PrepareError = Infallible;
    type ApplyError = std::io::Error;
    fn prepare(&self, c: Self::Config) -> std::result::Result<Self::Input, Infallible> {
        Ok(c)
    }
    fn inject(&self) -> InjectSpec {
        InjectSpec::none().require(Endpoint::NAME)
    }
    async fn apply(&self, ctx: Context, out: &Self::Input) -> std::io::Result<()> {
        let catalog = ctx
            .try_service::<Endpoint>()
            .map_err(std::io::Error::other)?;
        let out = out.clone();
        ctx.on::<Request, _>(observer_sync(move |_, (epoch, w): (u64, Work)| {
            let result = match w {
                Work::Observe(check) => {
                    check.run(&catalog);
                    return Ok(());
                }
                Work::Open => catalog
                    .0
                    .lock()
                    .map_err(|_| anyhow::anyhow!("形象库已停止"))
                    .and_then(|mut db| db.change(Op::Open))
                    .map(|s| View::Avatar(Box::new(s))),
                Work::Avatar {
                    op,
                    actor,
                    revision,
                } => catalog
                    .0
                    .lock()
                    .map_err(|_| anyhow::anyhow!("形象库已停止"))
                    .and_then(|mut db| db.apply_menu(op, &actor, revision))
                    .map(|s| View::Avatar(Box::new(s))),
                Work::Native(c) => c.run().map(View::Native),
                Work::Wasm(job) => job.execute().map(View::Action),
            };
            let _ = out.try_send((epoch, result));
            Ok::<_, Infallible>(())
        }))
        .map_err(std::io::Error::other)?;
        Ok(())
    }
}
pub struct Host {
    tx: Option<tokio::sync::mpsc::Sender<(u64, Work)>>,
    rx: mpsc::Receiver<Reply>,
    thread: Option<thread::JoinHandle<()>>,
    epoch: u64,
    pub busy: bool,
    gallery: gallery::Watch,
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
}
impl Host {
    pub fn start(db: Catalog) -> Result<(Self, Screen)> {
        // One foreground job and one optional read-only gallery check.
        let (tx, mut input) = tokio::sync::mpsc::channel(2);
        let (out, rx) = mpsc::sync_channel(2);
        let thread = thread::Builder::new()
            .name("pet-cordis".into())
            .spawn(move || {
                let run = || -> Result<()> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()?;
                    rt.block_on(async move {
                        let ctx = Context::new();
                        let service = ctx.provide(Arc::new(Endpoint(Mutex::new(db))))?;
                        let handle = ctx.spawn(PreparedPlugin::from_input(Adapter, out)).await?;
                        ensure!(handle.ready().await? == FiberState::Active);
                        while let Some(request) = input.recv().await {
                            if ctx
                                .emit::<Request>(Routing::Unscoped, request)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        handle.dispose().await?;
                        service.remove()?;
                        Ok(())
                    })
                };
                if let Err(e) = run() {
                    eprintln!("Cordis: {e:#}")
                }
            })?;
        let mut host = Self {
            tx: Some(tx),
            rx,
            thread: Some(thread),
            epoch: 0,
            busy: false,
            gallery: gallery::Watch::new(),
            cancel: None,
        };
        host.send(Work::Open)?;
        let (_, reply) = host.rx.recv_timeout(Duration::from_secs(15))?;
        host.busy = false;
        let View::Avatar(screen) = reply? else {
            anyhow::bail!("无启动形象")
        };
        Ok((host, *screen))
    }
    pub fn avatar(&mut self, op: Op, actor: &str, revision: i64) -> Result<()> {
        self.send(Work::Avatar {
            op,
            actor: actor.to_owned(),
            revision,
        })
    }
    pub fn send(&mut self, work: Work) -> Result<()> {
        ensure!(!self.busy, "正在切换形象或执行插件");
        if matches!(work, Work::Open | Work::Avatar { .. }) {
            self.gallery.discard();
        }
        self.epoch = self.epoch.wrapping_add(1);
        if let Work::Wasm(j) = &work {
            self.cancel = Some(j.cancellation());
        }
        self.tx
            .as_ref()
            .context("服务已关闭")?
            .try_send((self.epoch, work))
            .map_err(|_| anyhow::anyhow!("服务不可用"))?;
        self.busy = true;
        Ok(())
    }
    pub fn revoke(&mut self) {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn poll(&mut self) -> Option<Result<View>> {
        if !self.busy {
            return None;
        }
        match self.rx.try_recv() {
            Ok((id, v)) => {
                self.cancel = None;
                self.busy = false;
                (id == self.epoch).then_some(v)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => {
                self.busy = false;
                Some(Err(anyhow::anyhow!("插件服务已停止")))
            }
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.revoke();
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
pub fn verify_worker(good: plugins::Job, bad: plugins::Job) -> Result<()> {
    let db = Catalog::new(
        rusqlite::Connection::open_in_memory()?,
        Default::default(),
        "whale",
    )?;
    let (mut host, _) = Host::start(db)?;
    let wait = |h: &mut Host| -> Result<Option<Result<View>>> {
        let start = std::time::Instant::now();
        while h.busy {
            if let Some(v) = h.poll() {
                return Ok(Some(v));
            }
            ensure!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(2));
        }
        Ok(None)
    };
    host.send(Work::Wasm(bad))?;
    ensure!(matches!(wait(&mut host)?, Some(Err(_))));
    host.send(Work::Wasm(good.clone()))?;
    host.revoke();
    ensure!(wait(&mut host)?.is_none());
    let mut session = plugins::Session::default();
    host.send(Work::Wasm(session.authorize("hello", "whale", |_| true)?))?;
    ensure!(matches!(wait(&mut host)?, Some(Ok(View::Action(1)))));
    host.send(Work::Wasm(session.authorize("hello", "whale", |_| false)?))?;
    drop(host);
    println!(
        "PASS Cordis worker launch failure / cancellation / crash / stale / recovery / shutdown"
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn lifecycle() -> Result<()> {
        let ctx = Context::new();
        let (tx, rx) = mpsc::sync_channel(8);
        let h = ctx.spawn(PreparedPlugin::from_input(Adapter, tx)).await?;
        assert_eq!(h.ready().await?, FiberState::Pending);
        let service = Arc::new(Endpoint(Mutex::new(Catalog::new(
            rusqlite::Connection::open_in_memory()?,
            "missing".into(),
            "whale",
        )?)));
        let grant = ctx.provide(service.clone())?;
        let mut count = 0;
        for i in 1..=3 {
            if i == 2 {
                h.restart().await?;
            }
            if i == 3 {
                h.dispose().await?;
            } else {
                assert_eq!(h.ready().await?, FiberState::Active);
            }
            ctx.emit::<Request>(Routing::Unscoped, (i, Work::Open))
                .await?;
            count += rx.try_iter().count();
            assert_eq!(count, [1, 2, 2][i as usize - 1]);
            println!("activation={i} listened={count}");
        }
        let (tx, rx) = mpsc::sync_channel(8);
        let h = ctx.spawn(PreparedPlugin::from_input(Adapter, tx)).await?;
        assert_eq!(h.ready().await?, FiberState::Active);
        grant.remove()?;
        assert_eq!(h.ready().await?, FiberState::Pending);
        ctx.emit::<Request>(Routing::Unscoped, (4, Work::Open))
            .await?;
        assert_eq!(rx.try_iter().count(), 0);
        let _g = ctx.provide(service)?;
        assert_eq!(h.ready().await?, FiberState::Active);
        ctx.emit::<Request>(Routing::Unscoped, (5, Work::Open))
            .await?;
        assert_eq!(rx.try_iter().count(), 1);
        h.dispose().await?;
        Ok(())
    }
}

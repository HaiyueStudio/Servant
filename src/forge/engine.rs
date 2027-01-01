//! Build input is a two-bit goal. Only compiled guest code runs inside the
//! sandbox, with no WASI, guest paths, script hooks or dependency resolver.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wasmi::{
    Config, Engine, Instance, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};

const AGENT: &[u8] = include_bytes!("../../forge-agent/agent.wasm");
pub const PERMISSION: &str = "image.dimensions-date";
pub const ID: &str = "screenshot.archive";
pub const LABELS: [&str; 4] = [
    "日期 → 分辨率",
    "月份 → 分辨率",
    "分辨率 → 日期",
    "分辨率 → 月份",
];
pub type Row = [u32; 3];

pub fn goal(q: &str) -> Option<u8> {
    let s = q.trim();
    if let Some(i) = [
        ID,
        "screenshot.month",
        "screenshot.size",
        "screenshot.size-month",
    ]
    .iter()
    .position(|&x| x == s)
    {
        return Some(i as u8);
    }
    if !["截图", "屏幕快照", "截屏"].iter().any(|x| s.contains(x))
        || !["归档", "清单", "整理", "分类"]
            .iter()
            .any(|x| s.contains(x))
    {
        return None;
    }
    let month = s.contains("月份") || s.contains("按月");
    let size_first = s.contains("按分辨率") || s.contains("分辨率优先");
    Some(month as u8 + 2 * size_first as u8)
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    abi: u8,
    id: String,
    permission: String,
    pub goal: u8,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub manifest: Manifest,
    pub source: String,
    tests: Vec<(Row, u64)>,
    pub notes: String,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub draft: Draft,
    wasm: Vec<u8>,
}

fn sandbox(bytes: &[u8], builder: bool) -> Result<(Store<StoreLimits>, Instance)> {
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, bytes).context("无效 WASM")?;
    ensure!(
        module.imports().next().is_none(),
        "禁止导入宿主、文件和网络接口"
    );
    let limits = StoreLimitsBuilder::new()
        .instances(1)
        .tables(usize::from(builder))
        .table_elements(8192)
        .memories(usize::from(builder))
        .memory_size(if builder { 32 << 20 } else { 0 })
        .trap_on_grow_failure(true)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|l| l);
    store.set_fuel(if builder { 50_000_000 } else { 50_000 })?;
    let instance = Linker::new(&engine).instantiate_and_start(&mut store, &module)?;
    Ok((store, instance))
}
fn agent(request: Agent<'_>) -> Result<Vec<u8>> {
    // Fresh linear memory per operation. The compiler never shares state with
    // the code generator, the verifier or a previous run.
    let (mut store, instance) = sandbox(AGENT, true)?;
    let mem = instance
        .get_memory(&store, "memory")
        .context("compiler memory")?;
    let (op, arg) = match request {
        Agent::Generate(goal) => ("synthesize", goal as i32),
        Agent::Compile(text) => {
            ensure!(text.len() <= 4096, "源码过长");
            let ptr = instance
                .get_typed_func::<(), i32>(&store, "input")?
                .call(&mut store, ())?;
            mem.write(&mut store, ptr as usize, text.as_bytes())?;
            ("compile", text.len() as i32)
        }
    };
    let data = instance
        .get_typed_func::<i32, i64>(&store, op)?
        .call(&mut store, arg)? as u64;
    let len = data as u32 as usize;
    ensure!((1..=8192).contains(&len), "生成或编译失败");
    let mut out = vec![0; len];
    mem.read(&store, (data >> 32) as usize, &mut out)?;
    Ok(out)
}
enum Agent<'a> {
    Generate(u8),
    Compile(&'a str),
}

impl Draft {
    fn validate(&self, goal: u8) -> Result<()> {
        let m = &self.manifest;
        ensure!(
            m.id == ID && m.abi == 1 && m.goal == goal && goal < 4,
            "插件标识或接口不兼容"
        );
        ensure!(m.permission == PERMISSION, "插件请求越权");
        ensure!(
            (2..=12).contains(&self.tests.len())
                && (1..=4096).contains(&self.source.len())
                && self.notes.chars().count() <= 120
                && !self.notes.chars().any(char::is_control),
            "候选材料无效"
        );
        Ok(())
    }
    fn compile(self, goal: u8) -> Result<Bundle> {
        self.validate(goal)?;
        let wasm = agent(Agent::Compile(&self.source))?;
        let b = Bundle { draft: self, wasm };
        let mut plugin = b.load(goal)?;
        for &(row, want) in &b.draft.tests {
            ensure!(plugin.eval(row)? == want, "候选自测失败");
        }
        Ok(b)
    }
}
pub fn build(goal: u8) -> Result<Bundle> {
    let draft: Draft = serde_json::from_slice(&agent(Agent::Generate(goal))?)?;
    draft.compile(goal)
}
pub fn worker(goal: u8) -> Result<()> {
    use std::io::Write;
    let bytes = serde_json::to_vec(&build(goal)?)?;
    ensure!(bytes.len() <= 3500);
    std::io::stdout().write_all(&bytes)?;
    Ok(())
}
impl Bundle {
    pub fn goal(&self) -> u8 {
        self.draft.manifest.goal
    }
    pub fn digest(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
    pub fn load(&self, goal: u8) -> Result<Plugin> {
        self.draft.validate(goal)?;
        ensure!((8..=4096).contains(&self.wasm.len()), "插件尺寸超限");
        let (store, instance) = sandbox(&self.wasm, false)?;
        let func = instance.get_typed_func::<(i32, i32, i32), i64>(&store, "group")?;
        Ok(Plugin { store, func, goal })
    }
    pub fn certify(&self, goal: u8) -> Result<()> {
        let mut tool = self.load(goal)?;
        for &row in INDEPENDENT {
            tool.key(row)?;
        }
        Ok(())
    }
}
pub struct Plugin {
    store: Store<StoreLimits>,
    func: TypedFunc<(i32, i32, i32), i64>,
    pub goal: u8,
}
// These probes are compiled into the host. Never passed to the generator.
const INDEPENDENT: &[Row] = &[
    [0, 1, 1],
    [20240229, 800, 600],
    [20241201, 800, 600],
    [20241231, 800, 600],
    [20241231, 600, 800],
    [19991231, 16384, 1],
    [0, 3, 16384],
];
impl Plugin {
    fn eval(&mut self, row: Row) -> Result<u64> {
        let [date, w, h] = row;
        ensure!(
            date <= 99991231 && (1..=16384).contains(&w) && (1..=16384).contains(&h),
            "输入超出约定"
        );
        self.store.set_fuel(2048)?;
        let result = self
            .func
            .call(&mut self.store, (date as i32, w as i32, h as i32))? as u64;
        Ok(result)
    }
    pub fn key(&mut self, row: Row) -> Result<u64> {
        let [date, w, h] = row;
        let result = self.eval(row)?;
        // Independent, byte-oriented postcondition. Check actual data too.
        let d = match (date, self.goal) {
            (0, _) => i32::MAX as u32,
            (_, 1 | 3) => date / 100,
            _ => date,
        };
        let stamp = d.to_be_bytes();
        let size = [(w >> 8) as u8, w as u8, (h >> 8) as u8, h as u8];
        let (left, right) = if self.goal < 2 {
            (stamp, size)
        } else {
            (size, stamp)
        };
        let bytes = result.to_be_bytes();
        ensure!(
            bytes[..4] == left && bytes[4..] == right,
            "宿主复核未通过，已丢弃结果"
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_acceptance_and_failure_matrix() -> Result<()> {
        use crate::{
            forge::store::{Request, Review, active},
            memory::Memory,
        };
        let mut m = Memory::open(std::path::Path::new(":memory:"), "whale/dev")?;
        let approved = Review::prepare(&m, Request::open(&m, "screenshot.month")?, build(1)?)?;
        let stable = approved.digest.clone();
        approved.decide(&mut m, true)?;
        let reject = |candidate: Result<Bundle>| -> Result<()> {
            let req = Request::open(&m, ID)?;
            assert!(candidate.and_then(|b| Review::prepare(&m, req, b)).is_err());
            let old = active(&m)?.unwrap();
            assert_eq!(old.digest, stable);
            super::super::report::sample(&mut old.bundle.load(1)?)?;
            Ok(())
        };
        let guard = INDEPENDENT.to_vec();
        let b = build(0)?;
        b.certify(0)?;
        let mut d = b.draft.clone();
        d.source = "(module (".into();
        reject(d.compile(0))?;
        let mut d = b.draft.clone();
        d.manifest.permission = "files.write".into();
        reject(d.compile(0))?;
        let mut d = b.draft.clone();
        d.manifest.abi = 0;
        reject(d.compile(0))?;
        let mut v = serde_json::to_value(&b.draft)?;
        v["../tests"] = serde_json::json!("overwrite");
        assert!(serde_json::from_value::<Draft>(v).is_err());
        for source in [
            "(module (import \"wasi_snapshot_preview1\" \"path_open\" (func)))",
            "(module (memory 1) (func (export \"group\")(param i32 i32 i32)(result i64) i64.const 0))",
            "(module (func (export \"group\")(param i32 i32 i32)(result i64)(loop br 0) unreachable))",
        ] {
            let mut bad = b.clone();
            bad.wasm = wat::parse_str(source)?;
            reject(Ok(bad))?;
        }
        let mut liar = b.draft.clone();
        liar.source =
            "(module (func (export \"group\")(param i32 i32 i32)(result i64) i64.const 0))".into();
        for t in &mut liar.tests {
            t.1 = 0
        }
        let dishonest = liar.compile(0)?;
        reject(Ok(dishonest))?;
        assert_eq!(guard, INDEPENDENT);
        b.certify(0)?;
        Ok(())
    }
}

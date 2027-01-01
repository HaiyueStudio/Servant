//! Opt-in reply writers run separately from commands, games and background listeners.
//! No provider sees the answer before the user reviews and confirms their draft.
use super::*;
use std::sync::mpsc::TryRecvError;

#[derive(Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Format {
    id: String,
    label: String,
    description: String,
    limit: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    api: u32,
    id: String,
    version: String,
    sha256: String,
    formats: Vec<Format>,
}
#[derive(Clone, PartialEq)]
pub(crate) struct Writer {
    registration: Registration,
    format: Format,
}
fn safe_label(text: &str, limit: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= limit
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || " 、（），。·_-".contains(c))
}
fn load(id: &str) -> Result<Vec<Writer>> {
    let reg = Registration::load(id)?;
    let path = crate::pipe::home()?
        .join("extensions")
        .join(format!("{id}.reply"));
    let spec: Binding = serde_json::from_slice(&read(&path, 8192)?)?;
    ensure!(
        spec.api == 1
            && spec.id == reg.id
            && spec.version == reg.version
            && (1..=32).contains(&spec.version.len())
            && spec
                .version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            && spec.sha256 == reg.sha256
    );
    ensure!((1..=8).contains(&spec.formats.len()));
    let mut seen = std::collections::HashSet::new();
    for f in &spec.formats {
        ensure!(
            valid_id(&f.id)
                && seen.insert(f.id.as_str())
                && safe_label(&f.label, 20)
                && safe_label(&f.description, 52)
                && (1..=48000).contains(&f.limit)
        );
    }
    Ok(spec
        .formats
        .into_iter()
        .map(|format| Writer {
            registration: reg.clone(),
            format,
        })
        .collect())
}
pub(crate) fn available() -> Result<Vec<Writer>> {
    let base = crate::pipe::home()?.join("extensions");
    regular(&base, true).context("请先安装支持回复导出的扩展")?;
    let mut writers = vec![];
    for file in fs::read_dir(base)?.flatten().take(128) {
        if let Some(id) = file
            .file_name()
            .to_str()
            .and_then(|n| n.strip_suffix(".reply"))
            && let Ok(mut entries) = load(id)
        {
            writers.append(&mut entries);
        }
    }
    writers.sort_by_key(|w| w.registration.id.clone());
    ensure!(
        !writers.is_empty(),
        "没有可用的回复导出格式。请安装或更新支持此功能的扩展。"
    );
    Ok(writers)
}
impl Writer {
    pub fn label(&self) -> String {
        format!(
            "{}   ·   /{}   v{}",
            self.format.label, self.registration.id, self.registration.version
        )
    }
    pub fn description(&self) -> &str {
        &self.format.description
    }
    pub fn limit(&self) -> usize {
        self.format.limit
    }
    pub fn validate(&self, title: &str, body: &str) -> Result<()> {
        ensure!(
            !title.trim().is_empty()
                && title.encode_utf16().count() <= 128
                && !title.contains(['|', '｜'])
                && !title.chars().any(char::is_control),
            "标题须为 1–128 字，不含竖线或控制字符。"
        );
        ensure!(
            !body.trim().is_empty()
                && body.len() <= self.limit()
                && body
                    .chars()
                    .all(|c| !c.is_control() || matches!(c, '\n' | '\t')),
            "正文不能为空或含控制字符。此格式最多 {} 个 UTF-8 字节。",
            self.limit()
        );
        Ok(())
    }
    fn current(&self) -> Result<()> {
        ensure!(
            load(&self.registration.id).is_ok_and(|entries| entries.contains(self)),
            "扩展或导出格式已更改，请取消后重新核对。"
        );
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    notice: String,
}
pub(crate) struct Job {
    scope: String,
    source: String,
    rx: mpsc::Receiver<Result<String>>,
    cancel: Arc<AtomicBool>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Job {
    pub fn start(writer: Writer, scope: String, title: String, body: String) -> Result<Self> {
        writer.validate(&title, &body)?;
        writer.current()?;
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::<AtomicBool>::default();
        let stop = cancel.clone();
        let actor = scope.clone();
        let source = writer.label();
        std::thread::Builder::new()
            .name("reply-export".into())
            .spawn(move || {
                let execute = || -> Result<String> {
                    let mut child = writer
                        .registration
                        .launch_channel(stop.clone(), Channel::Export)?;
                    writer.current()?;
                    ensure!(!stop.load(Ordering::Acquire), "已结束本次导出");
                    let request =
                        json!({"scope":actor,"format":writer.format.id,"title":title,"body":body});
                    let result: Receipt = serde_json::from_value(child.call(request)?)?;
                    ensure!(
                        !result.notice.trim().is_empty() && result.notice.len() <= 8192,
                        "导出回执无效"
                    );
                    Ok(result.notice)
                };
                let _ = tx.send(execute());
            })?;
        Ok(Self {
            scope,
            source,
            rx,
            cancel,
        })
    }
    pub fn poll(job: &mut Option<Self>, scope: Option<&str>) -> Option<(String, String)> {
        let running = job.as_ref()?;
        if Some(running.scope.as_str()) != scope {
            *job = None;
            return None;
        }
        let result = match running.rx.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(_) => "未收到回执，请先检查成果，避免重复生成。".into(),
            Ok(Ok(s)) => s,
            Ok(Err(e)) => format!("未确认导出 · {e}\n请先检查是否已有文件，避免重复生成。"),
        };
        let source = running.source.clone();
        *job = None;
        Some((source, result))
    }
}

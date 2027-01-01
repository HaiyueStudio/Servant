//! Local, typed composition. Persist dependencies, never prompts, tool arguments or approvals.
use crate::{
    memory::Memory,
    panel::wide,
    presentation::{Action, Direction},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS pet_flow(scope TEXT NOT NULL,intent TEXT NOT NULL,recipe TEXT NOT NULL,PRIMARY KEY(scope,intent)) WITHOUT ROWID";
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Spec {
    name: String,
    version: String,
    permission: String,
    effect: String,
    input: Value,
    output: Value,
    sample: Value,
}
fn registry() -> Result<Vec<Spec>> {
    Ok(serde_json::from_str(include_str!(
        "../harness/catalog.json"
    ))?)
}
struct Plan {
    intent: String,
    recipe: String,
    actions: Vec<Action>,
    preview: String,
    permissions: String,
}
fn tool(action: &Action) -> &'static str {
    match action {
        Action::Wave {} => "pet_wave",
        Action::Say { .. } => "pet_say",
        Action::Point { .. } => "pet_point",
    }
}
fn parse(input: &str) -> Result<Vec<Action>> {
    let input = input.trim();
    let (gesture, text) = input.split_once('说').map_or((input, None), |(a, b)| {
        (a, Some(b.trim().trim_start_matches(['：', ':']).trim()))
    });
    let mut actions = Vec::new();
    if gesture.contains("挥手") || gesture.contains("挥挥手") {
        actions.push(Action::Wave {});
    }
    if gesture.contains('指') {
        let dirs = [
            ('左', Direction::Left),
            ('右', Direction::Right),
            ('上', Direction::Up),
            ('下', Direction::Down),
        ];
        let mut choices = dirs.iter().filter(|(s, _)| gesture.contains(*s));
        let direction = choices.next().context("请指定向左、右、上或下指。")?.1;
        ensure!(choices.next().is_none(), "一次只指定一个方向。");
        actions.push(Action::Point { direction });
    }
    if let Some(text) = text {
        actions.push(Action::Say {
            text: text.to_owned(),
        });
    }
    ensure!(
        actions.len() >= 2,
        "请组合两个动作，例如「挥手并说你好」或「向右指并说看这里」。"
    );
    for a in &actions {
        a.validate()?
    }
    Ok(actions)
}
fn plan(input: &str, tools: &[Spec]) -> Result<Plan> {
    let actions = parse(input)?;
    let mut preview = vec![];
    let mut steps = vec![];
    let mut labels = vec![];
    for a in &actions {
        let name = tool(a);
        let spec = tools
            .iter()
            .find(|s| s.name == name)
            .context("所需工具缺失，流程已停用。")?;
        let verb = &name[4..];
        ensure!(
            spec.permission == format!("present.{verb}")
                && spec.version.starts_with("1.")
                && spec.input["additionalProperties"] == false
                && spec.output["properties"]["accepted"]["type"] == "boolean",
            "接口版本或权限不兼容，流程已停用。"
        );
        let mut sample = spec.sample.clone();
        sample
            .as_object_mut()
            .context("样例无效")?
            .insert("tool".into(), json!(verb));
        let checked: Action = serde_json::from_value(sample)?;
        checked.validate()?;
        ensure!(tool(&checked) == name, "样例工具不匹配");
        preview.push(checked.label());
        labels.push(format!(
            "{} v{} · {} · {}",
            name, spec.version, spec.permission, spec.effect
        ));
        steps.push(json!([name, spec.version, spec.permission]));
    }
    let intent = actions.iter().map(tool).collect::<Vec<_>>().join("+");
    Ok(Plan {
        intent,
        actions,
        recipe: serde_json::to_string(&steps)?,
        preview: preview.join(" + "),
        permissions: labels.join("\n"),
    })
}
impl Plan {
    fn reusable(&self, m: &Memory) -> Result<bool> {
        let stored: Option<String> =
            m.db.query_row(
                "SELECT recipe FROM pet_flow WHERE scope=? AND intent=?",
                params![m.scope, self.intent],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = stored {
            ensure!(
                value == self.recipe,
                "保存的流程依赖已变化，当前已停用。请先清除旧流程后重新验证。"
            );
            return Ok(true);
        }
        Ok(false)
    }
    fn save(&self, m: &Memory) -> Result<()> {
        m.db.execute(
            "INSERT INTO pet_flow VALUES(?,?,?)",
            params![m.scope, self.intent, self.recipe],
        )?;
        Ok(())
    }
    fn authorize(self, approved: bool) -> Result<Vec<Action>> {
        ensure!(approved, "已取消本次运行。");
        Ok(self.actions)
    }
}
pub fn review(hwnd: HWND, m: &Memory, input: &str) -> Result<Vec<Action>> {
    if input.trim().is_empty() {
        let mut stmt =
            m.db.prepare("SELECT intent FROM pet_flow WHERE scope=? ORDER BY intent")?;
        let saved = stmt
            .query_map([&m.scope], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(
            !saved.is_empty(),
            "例如输入「挥手并说你好」，再点组合动作。"
        );
        if crate::chat::confirm(
            hwnd,
            "管理本地组合",
            &format!(
                "{}\n\n删除此范围内以上全部组合？不会删除其他记忆。",
                saved.join("\n")
            ),
        ) {
            m.db.execute("DELETE FROM pet_flow WHERE scope=?", [&m.scope])?;
            bail!("已清除本地组合。")
        }
        bail!("已保留本地组合。")
    }
    let plan = plan(input, &registry()?)?;
    let saved = plan.reusable(m)?;
    let title = if saved {
        "复用已保存的流程"
    } else {
        "组合动作 · 样例验证通过"
    };
    let prompt = format!(
        "{}\n\n样例预演　{}\n\n{}",
        plan.permissions,
        plan.preview,
        if saved {
            "是：继续确认本次运行　否：忘掉这个流程　取消：关闭"
        } else {
            "是：保存组合　否：只用一次　取消：关闭\n仅保存工具与版本，不保存文字、方向或授权。"
        }
    );
    let choice = unsafe {
        MessageBoxW(
            hwnd,
            wide(&prompt).as_ptr(),
            wide(title).as_ptr(),
            MB_YESNOCANCEL | MB_DEFBUTTON3 | MB_ICONQUESTION,
        )
    };
    match (saved, choice) {
        (true, IDNO) => {
            if crate::chat::confirm(hwnd, "忘记流程", "删除此范围的这项组合？") {
                m.db.execute(
                    "DELETE FROM pet_flow WHERE scope=? AND intent=?",
                    params![m.scope, plan.intent],
                )?;
                bail!("已忘记此流程。");
            } else {
                bail!("已取消。")
            }
        }
        (false, IDYES) => plan.save(m)?,
        (_, IDYES | IDNO) => {}
        _ => bail!("已取消。"),
    }
    let preview = plan
        .actions
        .iter()
        .map(Action::label)
        .collect::<Vec<_>>()
        .join(" + ");
    let approved = crate::chat::confirm(
        hwnd,
        "逐次授权",
        &format!("仅允许本次在桌宠上执行？\n\n{preview}\n\n只在本机显示，不发送给模型。"),
    );
    plan.authorize(approved)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plan_validate_save_reopen_and_reauthorize() -> Result<()> {
        let path = std::env::temp_dir().join(format!("pet-flow-{}.sqlite", std::process::id()));
        let db = Memory::open(&path, "maple/A")?;
        let mut tools = registry()?;
        let first = plan("挥手并说小树私有参数", &tools)?;
        assert!(
            !first.reusable(&db)?
                && !first.recipe.contains("小树")
                && !first.recipe.contains("approved")
        );
        assert_eq!(first.preview, "挥手 + 你好呀");
        first.save(&db)?;
        assert!(first.authorize(false).is_err());
        drop(db);
        let mut db = Memory::open(&path, "maple/A")?;
        let next = plan("挥挥手说再见", &tools)?;
        assert!(next.reusable(&db)?);
        for scope in ["whale/A", "maple/B"] {
            assert!(!next.reusable(&Memory::open(&path, scope)?)?)
        }
        assert_eq!(next.authorize(true)?[1].label(), "再见");
        assert!(plan("挥手并说你好", &tools)?.authorize(false).is_err());
        assert!(plan("操作电脑", &tools).is_err() && plan("指左指右说你好", &tools).is_err());
        assert_eq!(plan("向左指并说你好", &tools)?.actions.len(), 2);
        tools[0].version = "1.0.1".into();
        assert!(plan("挥手说重试", &tools)?.reusable(&db).is_err());
        tools[0].version = "2.0.0".into();
        assert!(plan("挥手说重试", &tools).is_err());
        tools.remove(0);
        assert!(plan("挥手说重试", &tools).is_err());
        db.clear()?;
        assert!(!plan("挥手说重试", &registry()?)?.reusable(&db)?);
        drop(db);
        std::fs::remove_file(path)?;
        Ok(())
    }
}

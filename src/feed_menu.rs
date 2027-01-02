use super::*;
use crate::{chat::confirm, panel::wide};

use windows_sys::Win32::{
    Foundation::HWND,
    System::Com::CoTaskMemFree,
    UI::{Shell::*, WindowsAndMessaging::*},
};
#[derive(Clone, Default)]
pub(super) struct View {
    scope: Option<String>,
    oldest: bool,
    pub(super) page: i64,
}
#[derive(Clone)]
pub(super) enum Resolution {
    Apply(String),
    Archive,
    Discard,
}
#[derive(Clone)]
pub(super) enum Action {
    Browse(View),
    Conflicts(bool, i64),
    Resolve(i64, Resolution),
    Label(String, String),
    Install(Option<PathBuf>),
    Add,
    Upgrade(String),
    Bundled(String),
    BindCollector(String),
    Rollback(String),
    Navigate(String, String),
    Clear(String),
    Hooks(String, bool, String),
    Edit(String, String),
    Change(String, Option<String>, bool, bool),
    Card(String, String, &'static str, String, i64),
    Forget(i64),
}
fn pick(hwnd: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let title = wide(title);
        let b = BROWSEINFOW {
            hwndOwner: hwnd,
            lpszTitle: title.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS,
            ..Default::default()
        };
        let p = SHBrowseForFolderW(&b);
        if p.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(p, buf.as_mut_ptr());
        CoTaskMemFree(p.cast());
        if ok == 0 {
            return None;
        }
        Some(PathBuf::from(
            String::from_utf16(&buf[..buf.iter().position(|i| *i == 0)?]).ok()?,
        ))
    }
}
fn line(menu: HMENU, flags: u32, id: usize, label: &str) {
    unsafe {
        AppendMenuW(menu, flags, id, wide(&label.replace('&', "&&")).as_ptr());
    }
}
fn sub(parent: HMENU, label: &str) -> HMENU {
    let m = unsafe { CreatePopupMenu() };
    line(parent, MF_POPUP, m as usize, label);
    m
}
fn item(m: HMENU, actions: &mut Vec<Action>, name: &str, a: Action) {
    line(m, MF_STRING, 1000 + actions.len(), name);
    actions.push(a)
}
fn display(s: &str) -> String {
    s.chars().take(54).collect()
}
impl Hub {
    pub fn menu(&mut self, parent: HMENU) -> Result<()> {
        use Action::*;
        let m = sub(parent, "工作卡片与任务来源");
        if self.sync_error {
            line(m, MF_GRAYED, 0, "工作同步异常，正在重试");
        }
        if !self.version_note.is_empty() {
            line(m, MF_GRAYED, 0, &self.version_note);
        }
        let actions = &mut self.actions;
        actions.clear();
        let add = sub(m, "安装来源插件");
        let sources = std::env::current_exe()?.with_file_name("sources");
        for (id, title) in [
            ("source.codex", "Codex 项目进度"),
            ("source.studio", "AIStudio 进度"),
            ("example.review", "第三方接入示例 · 七步回放"),
        ] {
            if !self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM packages WHERE id=?)",
                [id],
                |r| r.get::<_, bool>(0),
            )? {
                item(add, actions, title, Install(Some(sources.join(id))));
            }
        }
        item(add, actions, "选择第三方插件文件夹…", Install(None));
        let mut q = self
            .db
            .prepare("SELECT id,enabled FROM packages ORDER BY id")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let enabled: bool = r.get(1)?;
            let p = sub(
                m,
                &format!("{} · {}", id, if enabled { "已启用" } else { "已停用" }),
            );
            item(
                p,
                actions,
                if enabled { "停用" } else { "启用" },
                Change(id.clone(), None, false, !enabled),
            );
            let collector: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM feed_channels WHERE id=?)",
                [&id],
                |r| r.get(0),
            )?;
            if collector {
                if enabled {
                    item(
                        p,
                        actions,
                        "授权只读采集器或更换配对码…",
                        BindCollector(id.clone()),
                    );
                }
            } else if matches!(id.as_str(), "source.codex" | "source.studio") {
                item(p, actions, "更新为随宿主发行的组件…", Bundled(id.clone()));
            } else {
                if enabled {
                    item(p, actions, "选择新版来源包…", Upgrade(id.clone()));
                }
                if self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM feed_prior WHERE id=?)",
                    [&id],
                    |r| r.get::<_, bool>(0),
                )? {
                    item(p, actions, "回退来源和卡片…", Rollback(id.clone()));
                }
            }
            if id == "source.codex" && enabled {
                item(p, actions, "授权一个项目目录…", Add);
                let n: i64 =
                    self.db
                        .query_row("SELECT count(*) FROM scopes WHERE id=?", [&id], |r| {
                            r.get(0)
                        })?;
                line(
                    p,
                    MF_GRAYED,
                    0,
                    &format!("已授权 {n} 个项目 · 只收新事件，需信任新版 Hook"),
                );
            }
            let mut scopes = self.db.prepare(
                "SELECT s,root,identity,owner,paused,stale,coalesce(datetime(synced,'unixepoch','localtime'),'尚未同步'),(SELECT count(*) FROM events WHERE events.s=scopes.s),hook IS NOT NULL,coalesce((SELECT reason FROM feed_health h WHERE h.s=scopes.s),''),coalesce((SELECT name FROM feed_labels l WHERE l.s=scopes.s),'') FROM scopes WHERE id=? AND s NOT IN (SELECT archived FROM feed_prior) ORDER BY root",
            )?;
            let mut list = scopes.query([&id])?;
            while let Some(row) = list.next()? {
                let s: String = row.get(0)?;
                let root: String = row.get(1)?;
                let paused: bool = row.get(4)?;
                let label: String = row.get(10)?;
                let name = if !label.is_empty() {
                    &label
                } else if root.is_empty() {
                    "默认配置"
                } else {
                    root.trim_start_matches(r"\\?\")
                };
                let reason: String = row.get(9)?;
                let status = if !enabled {
                    "停用"
                } else if paused {
                    "已暂停"
                } else if row.get::<_, String>(3)? != self.owner {
                    "用户身份变化，请重新授权"
                } else if !root.is_empty()
                    && !scope::matches(&root, &row.get::<_, String>(2)?, Path::new(&root))
                {
                    "项目身份变化，请重新授权"
                } else if !reason.is_empty() {
                    &reason
                } else if row.get::<_, bool>(5)? {
                    "等待刷新，请核实程序或授权"
                } else {
                    "已连接来源"
                };
                let d = sub(p, &format!("{name} · {status}"));
                line(
                    d,
                    MF_GRAYED,
                    0,
                    &format!(
                        "上次同步 {} · 本地任务 {}",
                        row.get::<_, String>(6)?,
                        row.get::<_, i64>(7)?
                    ),
                );
                if row.get::<_, String>(3)? == self.owner {
                    item(
                        d,
                        actions,
                        "只看此范围的卡片",
                        Browse(View {
                            scope: Some(s.clone()),
                            ..View::default()
                        }),
                    );
                    if !root.is_empty() {
                        line(d, MF_GRAYED, 0, &display(&root));
                        item(
                            d,
                            actions,
                            "设置本机项目名…",
                            Label(s.clone(), label.clone()),
                        );
                    }
                }
                if collector && row.get::<_, String>(3)? == self.owner {
                    item(
                        d,
                        actions,
                        "撤销采集器并清除此范围…",
                        Change(id.clone(), Some(s.clone()), true, false),
                    );
                } else if !root.is_empty() {
                    let installed: bool = row.get(8)?;
                    if installed || enabled && !paused {
                        item(
                            d,
                            actions,
                            if installed {
                                "移除项目 Hook…"
                            } else {
                                "配置项目 Hook…"
                            },
                            Hooks(s.clone(), !installed, root.clone()),
                        );
                    }
                    item(d, actions, "清除本地记录并保留授权…", Clear(s.clone()));
                    item(
                        d,
                        actions,
                        if paused {
                            "恢复采集"
                        } else {
                            "暂停采集"
                        },
                        Change(id.clone(), Some(s.clone()), false, paused),
                    );
                    item(
                        d,
                        actions,
                        "移除授权并清除项目记录…",
                        Change(id.clone(), Some(s), true, false),
                    );
                } else {
                    line(d, MF_GRAYED, 0, "使用上级菜单管理来源")
                }
            }
            item(
                p,
                actions,
                "卸载并清除来源记录…",
                Change(id, None, true, false),
            );
        }
        line(m, MF_SEPARATOR, 0, "");
        let view = &self.view;
        let nav = sub(
            m,
            &format!(
                "查看全部 · 第 {} 页 · {} · {}",
                view.page + 1,
                if view.scope.is_some() {
                    "已筛选"
                } else {
                    "全部范围"
                },
                if view.oldest {
                    "等待最久优先"
                } else {
                    "待处理优先"
                }
            ),
        );
        item(nav, actions, "全部范围 · 首页", Browse(View::default()));
        item(
            nav,
            actions,
            if view.oldest {
                "待处理优先"
            } else {
                "等待最久优先"
            },
            Browse(View {
                page: 0,
                oldest: !view.oldest,
                ..view.clone()
            }),
        );
        if view.page > 0 {
            item(
                nav,
                actions,
                "上一页",
                Browse(View {
                    page: view.page - 1,
                    ..view.clone()
                }),
            );
        }
        let mut q=self.db.prepare("SELECT s,k,id,root,title,coalesce(manual,step),state,local,NOT enabled OR paused OR stale OR EXISTS(SELECT 1 FROM feed_replay r WHERE r.s=facts.s AND r.k=facts.k) OR (id IN ('source.codex','source.studio') AND NOT EXISTS (SELECT 1 FROM events e WHERE e.s=facts.s AND e.k=facts.k AND e.n=facts.rev)),snooze>unixepoch(),rev,body,coalesce((SELECT name FROM feed_labels l WHERE l.s=facts.s),''),max(0,unixepoch()-changed)/60,epoch,ready
            FROM facts JOIN scopes USING(s) JOIN packages USING(id)
            WHERE owner=?1 AND s NOT IN (SELECT archived FROM feed_prior) AND (?2 IS NULL OR s=?2)
            ORDER BY local='' DESC,CASE WHEN ?3 THEN state IN ('waiting','actionable') ELSE state='actionable' END DESC,
            CASE WHEN ?3 THEN changed ELSE -changed END,facts.rowid DESC LIMIT 25 OFFSET ?4")?;
        let mut rows = q.query(params![self.owner, view.scope, view.oldest, view.page * 24])?;
        let mut count = 0;
        while let Some(r) = rows.next()? {
            if count == 24 {
                item(
                    nav,
                    actions,
                    "下一页",
                    Browse(View {
                        page: view.page + 1,
                        ..view.clone()
                    }),
                );
                break;
            }
            count += 1;
            let s: String = r.get(0)?;
            let k: String = r.get(1)?;
            let id: String = r.get(2)?;
            let root: String = r.get(3)?;
            let project = Path::new(&root)
                .file_name()
                .and_then(|p| p.to_str())
                .unwrap_or(&id);
            let label: String = r.get(12)?;
            let project = if label.is_empty() { project } else { &label };
            let local: String = r.get(7)?;
            let state: String = r.get(6)?;
            let status = if !local.is_empty() {
                &local
            } else if r.get::<_, bool>(8)? {
                "待刷新"
            } else if r.get::<_, bool>(9)? {
                "已暂缓"
            } else {
                match &*state {
                    "actionable" => "待处理",
                    "done" => "已结束",
                    "withdrawn" => "已撤回",
                    "waiting" => "等待中",
                    _ => "未知",
                }
            };
            let c = sub(
                m,
                &format!(
                    "{} · {} · {}",
                    status,
                    display(project),
                    display(&r.get::<_, String>(4)?)
                ),
            );
            line(c, MF_GRAYED, 0, &r.get::<_, String>(5)?);
            line(
                c,
                MF_GRAYED,
                0,
                &format!("距上次变化 {} 分钟", r.get::<_, i64>(13)?),
            );
            let body: serde_json::Value = serde_json::from_str(&r.get::<_, String>(11)?)?;
            line(
                c,
                MF_GRAYED,
                0,
                &format!(
                    "{} · r{} · {}",
                    id,
                    r.get::<_, i64>(10)?,
                    display(&body["evidence"].to_string())
                ),
            );
            if id == "source.studio" && self.studio_key.as_ref() == Some(&s) {
                item(
                    c,
                    actions,
                    "回到 AIStudio 任务",
                    Navigate(s.clone(), k.clone()),
                );
            }
            item(c, actions, "修改我的下一步…", Edit(s.clone(), k.clone()));
            for op in ["稍后 10 分钟", "已完成", "已忽略", "恢复跟踪", "独立保存"]
            {
                if op == "稍后 10 分钟"
                    && (state != "actionable" || !local.is_empty() || r.get::<_, bool>(8)?)
                {
                    continue;
                }
                item(
                    c,
                    actions,
                    op,
                    Card(s.clone(), k.clone(), op, r.get(14)?, r.get(15)?),
                );
            }
        }
        if count == 0 {
            line(m, MF_GRAYED, 0, "暂无工作卡片")
        }
        let (archived, page) = self.conflicts;
        let list = sub(
            m,
            &format!(
                "回退{} · 第 {} 页",
                if archived { "归档" } else { "待核对" },
                page + 1
            ),
        );
        item(
            list,
            actions,
            if archived {
                "查看待核对"
            } else {
                "查看归档"
            },
            Conflicts(!archived, 0),
        );
        if page > 0 {
            item(list, actions, "上一页", Conflicts(archived, page - 1));
        }
        let mut conflicts=self.db.prepare("SELECT c.number,c.id,c.k,c.title,c.rev,c.manual,c.local,
            CASE WHEN c.snooze>0 THEN datetime(c.snooze,'unixepoch','localtime') ELSE '无' END,
            (SELECT json_array(sc.s,sc.epoch,f.rev,f.ready,f.manual,f.local,f.snooze)
             FROM scopes sc JOIN facts f USING(s) JOIN packages USING(id)
             WHERE sc.id=c.id AND sc.owner=c.owner AND f.k=c.k AND NOT paused AND NOT stale AND enabled
             AND NOT EXISTS(SELECT 1 FROM feed_replay WHERE s=sc.s AND k=c.k))
            FROM feed_conflicts c WHERE c.owner=? AND c.archived=? ORDER BY number DESC LIMIT 25 OFFSET ?")?;
        let mut rows = conflicts.query(params![self.owner, archived, page * 24])?;
        let mut n = 0;
        while let Some(r) = rows.next()? {
            if n == 24 {
                item(list, actions, "下一页", Conflicts(archived, page + 1));
                break;
            }
            n += 1;
            let number: i64 = r.get(0)?;
            let p = sub(
                list,
                &format!(
                    "#{} · {} · {} · r{}",
                    number,
                    display(&r.get::<_, String>(3)?),
                    display(&r.get::<_, String>(2)?),
                    r.get::<_, i64>(4)?
                ),
            );
            line(
                p,
                MF_GRAYED,
                0,
                &format!("{} · {}", r.get::<_, String>(1)?, r.get::<_, String>(2)?),
            );
            line(
                p,
                MF_GRAYED,
                0,
                &format!(
                    "我的下一步 · {}",
                    r.get::<_, Option<String>>(5)?
                        .as_deref()
                        .unwrap_or("使用来源文字")
                ),
            );
            line(
                p,
                MF_GRAYED,
                0,
                &format!(
                    "处理状态 · {}　暂缓至 · {}",
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?
                ),
            );
            if !archived {
                if let Some(stamp) = r.get::<_, Option<String>>(8)? {
                    item(
                        p,
                        actions,
                        "采用到当前事项…",
                        Resolve(number, Resolution::Apply(stamp)),
                    );
                } else {
                    line(p, MF_GRAYED, 0, "未匹配已同步的事项，暂不能采用");
                }
                item(p, actions, "归档", Resolve(number, Resolution::Archive));
                item(p, actions, "放弃…", Resolve(number, Resolution::Discard));
            }
        }
        if n == 0 {
            line(list, MF_GRAYED, 0, "暂无记录");
        }
        let saved = sub(m, "独立保存的事项");
        let mut q = self
            .db
            .prepare("SELECT rowid,title,step FROM saved ORDER BY rowid DESC LIMIT 24")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let p = sub(saved, &display(&r.get::<_, String>(1)?));
            line(p, MF_GRAYED, 0, &r.get::<_, String>(2)?);
            item(p, actions, "删除保存的事项…", Forget(r.get(0)?));
        }
        Ok(())
    }
    pub fn select(
        &mut self,
        hwnd: HWND,
        id: usize,
        monitor: Option<&crate::monitor::Monitor>,
    ) -> Result<()> {
        match self.actions.get(id - 1000).context("菜单已过期")?.clone() {
            Action::Browse(view) => {
                self.view = view;
            }
            Action::Label(s, mut label) => {
                if edit_step(hwnd, &mut label, "本机项目名 · 留空恢复目录名")? {
                    ensure!(
                        label.is_empty() || data::plain(&label, 48),
                        "请输入最多 48 字的单行名称"
                    );
                    self.db.execute("INSERT OR REPLACE INTO feed_labels SELECT s,? FROM scopes WHERE s=? AND owner=?",params![label,s,self.owner])?;
                }
            }
            Action::Conflicts(archived, page) => self.conflicts = (archived, page),
            Action::Resolve(number, choice) => {
                let ok = match &choice {
                    Resolution::Archive => true,
                    Resolution::Discard => confirm(
                        hwnd,
                        "放弃回退记录",
                        &format!("永久删除待核对记录 #{number}？当前事项不会改变。"),
                    ),
                    Resolution::Apply(_) => confirm(
                        hwnd,
                        "采用人工修改",
                        &format!(
                            "将记录 #{number} 的下一步和本地处理状态用于当前同键事项，覆盖当前人工修改。仍有效的预约仅用于当前待办。继续？"
                        ),
                    ),
                };
                if ok {
                    self.resolve_conflict(number, choice)?;
                }
            }
            Action::BindCollector(id) => {
                let mut account = String::new();
                let mut area = String::new();
                if edit_step(hwnd, &mut account, "账号代号 · 不要填写密码或凭据")?
                    && edit_step(hwnd, &mut area, "工作区或项目代号")?
                    && confirm(
                        hwnd,
                        "授权只读采集器",
                        &format!(
                            "来源 {id}\n账号代号 {account}\n范围 {area}\n只接收脱敏卡片，不能发送消息。相同范围的旧配对码会失效。只将新配对码交给可信本机采集器。继续？"
                        ),
                    )
                {
                    let secret = format!("{}{}", token()?, token()?);
                    let mut display = secret.clone();
                    if edit_step(hwnd, &mut display, "复制一次性显示的配对码，保存后生效")?
                    {
                        ensure!(display == secret, "配对码已改动，未授权");
                        self.bind_collector(&id, &account, &area, &secret)?;
                    }
                }
            }
            Action::Bundled(id) => {
                let p = Package::inspect(
                    &std::env::current_exe()?.with_file_name("sources").join(&id),
                )?;
                ensure!(p.id == id);
                if confirm(
                    hwnd,
                    "更新内置进度来源",
                    "保留项目授权和工作卡片，切换至当前宿主内置的隔离组件。旧版项目 Hook 需移除后重新配置和信任。继续？",
                ) {
                    self.replace_bundled(&p)?;
                }
            }
            Action::Upgrade(id) => {
                if let Some(dir) = pick(hwnd, "选择同一来源的新版文件夹") {
                    let p = Package::inspect(&dir)?;
                    ensure!(p.id == id, "来源 ID 不同");
                    if confirm(
                        hwnd,
                        "升级工作来源",
                        &format!(
                            "{} {}\n{}\n{}\n\n确认使用 AppContainer 隔离运行新版？会用当前游标探测并保留旧版卡片快照。请确认账号和过滤条件一致。",
                            id,
                            p.m["version"],
                            dir.display(),
                            p.digest
                        ),
                    ) {
                        self.upgrade(p)?;
                    }
                }
            }
            Action::Rollback(id) => {
                if confirm(
                    hwnd,
                    "回退工作来源",
                    "恢复旧程序和升级时的卡片与游标。相同事项和修订保留人工修改，冲突单列待核对。升级后的自动数据不会合并。继续？",
                ) {
                    self.restore(&id, false)?;
                }
            }
            Action::Install(path) => {
                let Some(path) =
                    path.or_else(|| pick(hwnd, "选择包含 plugin.json 和 exe 的工作来源插件"))
                else {
                    return Ok(());
                };
                let p = Package::inspect(&path)?;
                let detail = match &*p.id {
                    _ if p.m["collector_input"] == true => {
                        "隔离的只读卡片入口。安装后需要按账号和项目范围配对。停用将使配对码失效。"
                    }
                    "source.codex" => "初始项目为空。需另行授权目录，不改动 Codex Hook 配置。",
                    "source.studio" => "读取 AIStudio 发送给桌宠的任务状态。",
                    _ => "在 AppContainer 中执行，不授予网络或桌宠内部权限。",
                };
                if confirm(
                    hwnd,
                    "安装并启用工作来源",
                    &format!(
                        "{}  {}\n{}\n权限 {}\n{}\n包指纹 {}\n\n仅安装可信来源。官方固定指纹来源以当前用户身份运行。",
                        p.id,
                        p.m["version"],
                        p.dir.display(),
                        p.m["permissions"],
                        detail,
                        p.digest
                    ),
                ) {
                    self.install(&p)?;
                }
            }
            Action::Navigate(s, k) => {
                let m = monitor.context("AIStudio 任务通道不可用")?;
                let task = m
                    .tasks
                    .list()
                    .into_iter()
                    .find(|t| {
                        !t.harness
                            && t.peer.is_some()
                            && scope::hash(&s, &[&t.project, &t.row.id]) == k
                    })
                    .context("任务已断开或已切换轮次")?;
                m.navigate(&task)?;
            }
            Action::Add => {
                if let Some(path) = pick(hwnd, "选择要监听的 Codex 项目根目录") {
                    let (root, key) = scope::bind(&path)?;
                    if confirm(
                        hwnd,
                        "授权 Codex 进度",
                        &format!(
                            "{}\n\n本机当前 Windows 用户 · Codex Hook。仅接收此项目及普通子目录的新进度。会话和轮次标识经散列后保存，不保存提示词、命令或结果。不跨项目或分享给模型。保存在本机 %LOCALAPPDATA%\\HaiyuePet\\feeds。",
                            root.trim_start_matches(r"\\?\")
                        ),
                    ) {
                        ensure!(scope::bind(&path)? == (root, key));
                        self.add(&path)?;
                    }
                }
            }
            Action::Hooks(s, install, name) => {
                let verb = if install { "加入" } else { "移除" };
                if confirm(
                    hwnd,
                    "项目级 Codex Hook",
                    &format!(
                        "将在 {name}\\.codex\\hooks.json {verb}六项桌宠命令，涉及提交、权限请求、工具前后、停止和中断。保留其他命令。转接程序是当前桌宠的独立副本，保存到本机用户目录。\n\n配置含本机路径，请勿提交。不会更改全局设置或信任状态。安装后需在 Codex /hooks 核实并信任。继续？"
                    ),
                ) {
                    self.local_hooks(&s, install, &std::env::current_exe()?)?;
                }
            }
            Action::Clear(s) => {
                if confirm(
                    hwnd,
                    "清除项目卡片",
                    "清除本项目的自动记录、进度和提醒，保留目录授权和独立事项。从下一轮重新监听。继续？",
                ) {
                    self.clear_project(&s)?;
                }
            }
            Action::Edit(s, k) => {
                let mut v: String = self.db.query_row(
                    "SELECT coalesce(manual,step) FROM facts WHERE s=? AND k=?",
                    [&s, &k],
                    |r| r.get(0),
                )?;
                if edit_step(hwnd, &mut v, "我的下一步 · 留空恢复来源文字")? {
                    ensure!(
                        v.is_empty() || data::plain(&v, 240),
                        "请填写最多 240 个字的单行文本"
                    );
                    self.db.execute(
                        "UPDATE facts SET manual=nullif(?,'') WHERE s=? AND k=?",
                        [&v, &s, &k],
                    )?;
                }
            }
            Action::Change(id, project, remove, on) => {
                if !remove
                    || confirm(
                        hwnd,
                        "移除来源或项目",
                        "将清除关联授权、游标、自动卡片和提醒。独立保存的事项保留。继续？",
                    )
                {
                    self.change(&id, project.as_deref(), remove, on)?;
                }
            }
            Action::Card(s, k, op, epoch, ready) => self.card(&s, &k, op, &epoch, ready)?,
            Action::Forget(row) => {
                if confirm(hwnd, "删除独立事项", "确定删除这条已保存的事项？") {
                    self.db.execute("DELETE FROM saved WHERE rowid=?", [row])?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn resolve_conflict(&mut self, number: i64, choice: Resolution) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Resolution::Apply(stamp) = &choice {
            let (s,k,ready,seconds):(String,String,i64,i64)=tx.query_row(
                "SELECT sc.s,f.k,f.ready,CASE WHEN c.local='' AND f.state='actionable' THEN max(0,c.snooze-unixepoch()) ELSE 0 END
                 FROM feed_conflicts c JOIN scopes sc ON sc.id=c.id AND sc.owner=c.owner
                 JOIN packages p ON p.id=sc.id JOIN facts f ON f.s=sc.s AND f.k=c.k
                 WHERE c.number=? AND c.owner=? AND NOT c.archived AND NOT sc.paused AND NOT sc.stale AND p.enabled
                 AND NOT EXISTS(SELECT 1 FROM feed_replay WHERE s=sc.s AND k=c.k)
                 AND json_array(sc.s,sc.epoch,f.rev,f.ready,f.manual,f.local,f.snooze)=?",
                 params![number,self.owner,stamp],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).context("事项已变化，请重新核对")?;
            tx.execute("UPDATE facts SET manual=c.manual,local=c.local,snooze=0 FROM feed_conflicts c WHERE c.number=? AND facts.s=? AND facts.k=?",params![number,s,k])?;
            tx.execute("UPDATE notices SET pending=0 WHERE s=? AND k=? AND EXISTS(SELECT 1 FROM feed_conflicts WHERE number=? AND local<>'')",params![s,k,number])?;
            if seconds > 0 {
                data::snooze(&tx, &s, &k, ready, seconds)?;
            }
        }
        let sql = if matches!(choice, Resolution::Discard) {
            "DELETE FROM feed_conflicts WHERE number=? AND owner=? AND NOT archived"
        } else {
            "UPDATE feed_conflicts SET archived=1 WHERE number=? AND owner=? AND NOT archived"
        };
        ensure!(
            tx.execute(sql, params![number, self.owner])? == 1,
            "记录已处理或已过期"
        );
        tx.commit()?;
        self.conflicts.1 = 0;
        Ok(())
    }

    pub(super) fn card(
        &mut self,
        s: &str,
        k: &str,
        op: &str,
        epoch: &str,
        ready: i64,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM scopes JOIN facts USING(s) WHERE s=? AND k=? AND owner=? AND epoch=? AND ready=? AND s NOT IN (SELECT archived FROM feed_prior))",
            params![s,k,self.owner,epoch,ready],|r|r.get::<_,bool>(0))?,"卡片已更新，请重新打开菜单");
        match op {
            "独立保存" => {
                tx.execute(
                    "INSERT OR IGNORE INTO saved SELECT title,coalesce(manual,step) FROM facts WHERE s=? AND k=?",
                    [s, k],
                )?;
            }
            "稍后 10 分钟" => {
                let id: String =
                    tx.query_row("SELECT id FROM scopes WHERE s=?", [s], |r| r.get(0))?;
                scope::grant(&tx, s, epoch, &id)?;
                data::snooze(&tx, s, k, ready, 600)?;
            }
            _ => {
                tx.execute(
                    "UPDATE facts SET local=?,snooze=0 WHERE s=? AND k=?",
                    [if op == "恢复跟踪" { "" } else { op }, s, k],
                )?;
                tx.execute("UPDATE notices SET pending=0 WHERE s=? AND k=?", [s, k])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

// Native modal editor. No shell, clipboard or model involved.
fn edit_step(owner: HWND, value: &mut String, title: &str) -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::{LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
    };
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
        unsafe {
            match msg {
                WM_INITDIALOG => {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, l);
                    SetDlgItemTextW(hwnd, 101, wide(&*(l as *const String)).as_ptr());
                    1
                }
                WM_COMMAND if [IDOK, IDCANCEL].contains(&((w & 65535) as i32)) => {
                    let ok = w & 65535 == IDOK as usize;
                    if ok {
                        let v = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut String;
                        if !v.is_null() {
                            *v = crate::chat::read(GetDlgItem(hwnd, 101)).trim().to_owned();
                        }
                    }
                    EndDialog(hwnd, ok as isize);
                    1
                }
                WM_CLOSE => {
                    EndDialog(hwnd, 0);
                    1
                }
                _ => 0,
            }
        }
    }
    // Standard DLGTEMPLATE followed by three DWORD-aligned DLGITEMTEMPLATE entries.
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_CENTER as u32 | DS_MODALFRAME as u32;
    let mut buf = vec![
        style as u16,
        (style >> 16) as u16,
        0,
        0,
        3,
        0,
        0,
        260,
        62,
        0,
        0,
    ];
    buf.extend(wide(title));
    for (x, y, width, id, class, mode, name) in [
        (7, 8, 246, 101, 0x81, WS_BORDER | ES_AUTOHSCROLL as u32, ""),
        (144, 36, 52, 1, 0x80, BS_DEFPUSHBUTTON as u32, "保存"),
        (201, 36, 52, 2, 0x80, 0, "取消"),
    ] {
        if buf.len() % 2 == 1 {
            buf.push(0)
        }
        let style = WS_CHILD | WS_TABSTOP | WS_VISIBLE | mode;
        buf.extend([
            style as u16,
            (style >> 16) as u16,
            0,
            0,
            x,
            y,
            width,
            16,
            id,
            0xffff,
            class,
        ]);
        buf.extend(wide(name));
        buf.push(0);
    }
    let aligned: Vec<u32> = buf
        .chunks(2)
        .map(|p| u32::from(p[0]) + (u32::from(*p.get(1).unwrap_or(&0)) << 16))
        .collect();
    let r = unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(std::ptr::null()),
            aligned.as_ptr().cast(),
            owner,
            Some(proc),
            value as *mut _ as isize,
        )
    };
    ensure!(r >= 0, "无法创建编辑框");
    Ok(r == 1)
}

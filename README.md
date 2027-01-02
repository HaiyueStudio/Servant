# Servant

海月桌宠的 Windows 原生宿主。Rust 和 wgpu 负责窗口、透明渲染和 HYA 动画。宿主管理聊天、角色与项目记忆、任务事件、形象包、WASM 工具和进程扩展。可执行文件沿用 `HaiyuePet.exe`，数据目录沿用 `%LOCALAPPDATA%\HaiyuePet`。

## 构建和启动

需要 Windows x64、PowerShell 7.4+、支持 2024 edition 的 Rust stable MSVC、Visual Studio C++ 构建工具、Windows SDK 和 WebView2 Runtime。首次构建会下载 Cargo 依赖。

```powershell
./tools/build.ps1 -Check
./dist/HaiyuePet.exe --smoke
./dist/HaiyuePet.exe
```

`-Check` 运行格式、Clippy 和默认测试。脚本也会构建工作来源及提醒示例，根据本次构建的二进制更新 `src/feed-pins.txt` 和 `src/service-pins.txt`，然后编译宿主。只编译宿主可使用 `cargo build --release --locked --bin haiyue-pet`。

未安装形象包时使用备用形象。将独立形象包放在程序旁的 `avatars/<id>/`，从右键菜单预览、安装和切换。仓库仅包含备用形象、创作参考、测试素材和通用动作定义。完整形象包、游戏、策略、训练脚本和用户数据库均独立于本仓库。

## 扩展边界

- [原生扩展协议](EXTENSIONS.md) 约定注册、启动、指令、动画和停止行为。宿主不会扫描或执行未注册的 EXE。
- [扩展调度](src/extensions.rs) 只传递当前作用域和用户明确发给扩展的命令。普通聊天、记忆库与任务内容不作为该接口的输入。
- [另存回复](src/chat/export.rs) 支持先编辑最后一次完整回复或其选区，核对后单独授权一次本机扩展生成文件。格式来自扩展，普通聊天不会自动调用。详见[注册与协议](EXTENSIONS.md)。
- [后台收件统计](src/extensions/inbox.rs) 由用户显式开启，允许一个只传项目计数的通道与前台扩展并行。
- [形象加载](src/cast.rs) 负责形象安装、版本与档案绑定。动作通过 [语义表](src/daily.rs) 解析，角色可自行提供不同表现。
- [任务桥接](harness/README.md) 和 [工作来源](WORK-FEEDS.md) 独立于前台扩展。宿主不要求安装任何游戏或连接任何游戏仓库。

## 本地形象管理接口

本地管理工具可以通过原生程序的 --appearance 接口读取安装状态、预览动作和提交变更。程序从当前 LOCALAPPDATA 对应的角色注册表解析已安装的声明与素材。以下示例使用现有档案，只显示摘要。

    $pet = './dist/HaiyuePet.exe'
    $state = & $pet --appearance status | ConvertFrom-Json
    $state.assets
    & $pet --appearance reel-asset haiyue.whale think | ConvertFrom-Json | Select-Object name, action, duration, fallback

- status 返回 gallery_api、providers、assets、current 和 revision。current 可能为空。revision 用于检测管理界面预览后发生的变化，不代表授权凭证。
- reel-asset 接受素材 ID 和动作 ID，以只读方式打开注册表并验证当前快照及父插件。reel-source 接受解包目录、依赖声明文件、父插件文件和动作 ID，离线验证后预览，不安装。调用方需事先核对本地来源与文件摘要。预览结果 v=1，png 为 Base64 编码的 768×512 RGBA 图集，frames 提供归一化 uv 和 place。按 duration 秒等距播放，最多 360 个采样点。fallback 列出缺失而使用保底动作的语义名称。
- 图形管理器在变更命令前加 if-match 和最近读取的 revision。宿主在同一写事务内检查状态。wear-asset 参数依次为新素材 ID、预期的当前档案 ID、预期的原素材 ID，仅修改匹配档案的穿戴。0.43.0 起运行中的桌宠会跟随同一档案的外部形象更新。已有的独立安装调用仍可使用不带 if-match 的形式。
- [后台同步](src/runtime/gallery.rs) 在正常桌宠会话启用。约每 650 毫秒在工作线程检查一次同一 SQLite 连接的 data_version。未变化时不扫描素材。发生外部提交后，重新校验当前档案的快照和父插件，并更新图集、动作和头像。旧回复、试穿中的更新及其他档案的回执均不会直接套用。工作线程繁忙或数据库锁定时可能延后。
- 桌宠菜单的变更在同一事务内核对档案和连接内版本，过时的操作须刷新后重选。该版本仅在当前进程的连接内比较，与管理命令的 revision 不通用。本机散装素材目录的文件变动仍需手动刷新。
- 画廊、索引和素材留在 Servant-Plugins。内核无须捆绑它们。管理命令是本地程序接口，请勿以聊天文本直接拼接执行。

## 可选的形象验收

将 `SERVANT_AVATAR_SOURCE` 指向含 `assets/daily/` 原图和 `avatars/` 完整形象包的外部目录后，运行以下命令。GPU 测试还要求将三个包放入 `dist/avatars/`。

```powershell
cargo test --release --locked --bin haiyue-pet -- --ignored duel_poses_and_lines game_frames_are_registered_and_complete registered_transparent_pages validate_all_actions_and_bindings
./tools/check-avatars.ps1
```

默认测试不启动外部账号或真实对局。其他标记为 ignored 的测试各自要求专用环境，请按测试说明单独运行。

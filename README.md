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
- [后台收件统计](src/extensions/inbox.rs) 由用户显式开启，允许一个只传项目计数的通道与前台扩展并行。
- [形象加载](src/cast.rs) 负责形象安装、版本与档案绑定。动作通过 [语义表](src/daily.rs) 解析，角色可自行提供不同表现。
- [任务桥接](harness/README.md) 和 [工作来源](src/feeds.rs) 独立于前台扩展。宿主不要求安装任何游戏或连接任何游戏仓库。

## 可选的形象验收

将 `SERVANT_AVATAR_SOURCE` 指向含 `assets/daily/` 原图和 `avatars/` 完整形象包的外部目录后，运行以下命令。GPU 测试还要求将三个包放入 `dist/avatars/`。

```powershell
cargo test --release --locked --bin haiyue-pet -- --ignored duel_poses_and_lines game_frames_are_registered_and_complete registered_transparent_pages validate_all_actions_and_bindings
./tools/check-avatars.ps1
```

默认测试不启动外部账号或真实对局。其他标记为 ignored 的测试各自要求专用环境，请按测试说明单独运行。

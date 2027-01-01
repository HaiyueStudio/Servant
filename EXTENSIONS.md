# 原生进程扩展 v1

宿主只通过标准输入、输出交换单行 UTF-8 JSON-RPC 2.0。协议实现见 [protocol.rs](src/protocol.rs)、[bridge.rs](src/bridge.rs) 和 [extensions.rs](src/extensions.rs)。扩展可独立发布和升级，无需修改 Cargo 依赖或重新编译宿主。

## 注册与信任

安装器在当前用户的 `%LOCALAPPDATA%\HaiyuePet\extensions\<id>.json` 写入以下记录。示例摘要是占位值，安装器须写入经审核程序的真实 SHA-256 小写十六进制摘要。使用 UTF-8 无 BOM，建议原子替换。

```json
{
  "id": "sample",
  "title": "示例工具",
  "version": "1.0.0",
  "executable": "D:\\Tools\\Sample\\sample.exe",
  "sha256": "0000000000000000000000000000000000000000000000000000000000000000"
}
```

ID 限 1 至 32 个小写 ASCII 字母、数字或连字符。文件名与 ID 一致。注册表可由当前用户修改，摘要用于检测已注册程序变动。它不证明发布者身份。**原生扩展以当前用户权限执行，拥有普通桌面程序的文件和网络访问能力。** 仅注册来源可信的程序。作业对象用于结束进程树，不提供权限隔离。

右键「能力插件」选择扩展，或发送 `/sample 指令`。空指令等同打开菜单。每次只激活一个前台扩展，切换扩展、角色、项目或选择「停止前台扩展」会取消旧通道。删除或改名注册文件可停用，宿主会在轮询时检查。交互窗口阻塞期间可以通过停止扩展取消。卸载时由安装器负责移除注册和处理私有数据。

## 通信

宿主锁定可执行文件、核对摘要，在程序目录下以 `--stdio` 启动，首个请求为 `initialize`。请求与回复的 id 使用相同字符串。每帧含换行不超过 256 KiB，日志写到 stderr。初始化参数包含 `instance`、`protocol: 1`、`mode: "live"` 和 `grants: ["presentation.suggest","command.explicit","actor.scope"]`。回复的 result 必须匹配注册信息。

```json
{"jsonrpc":"2.0","id":"h-1","result":{"id":"sample","version":"1.0.0","protocol":1,"services":["desktop.extension/v1"]}}
```

后续请求方法名为 `desktop.request`。扩展按收到的完整 scope 隔离自己的存储，不能把作用域直接拼接到文件路径。命令和菜单最长等待 10 分钟，普通轮询 15 秒。显示状态超过 1 秒没有刷新即失效。

```json
{"jsonrpc":"2.0","id":"h-2","method":"desktop.request","params":{"op":"command","scope":"whale/demo","text":"查看进度"}}
{"jsonrpc":"2.0","id":"h-2","result":{"active":true,"animation":"think","notice":"正在检查。"}}
```

| 操作 | 扩展行为 |
| --- | --- |
| menu | 在扩展进程中打开自己的菜单 |
| command | 处理去掉命令前缀的 text |
| poll | 返回最新状态，空闲返回空对象 |
| shutdown | 独立的 JSON-RPC 方法。清理并退出，允许被宿主强制终止 |

结果字段均可省略。active 表示活动中，writing 表示正在编写，animation 使用语义表中的动作名。reaction 为一次性的动作名与短句二元数组，note 为标题与 Markdown 内容二元数组，notice 为一次性本地提示。target 为窗口句柄整数与归一化动作对象组成的数组，例如 `[123,{"kind":"run","x":0.25,"y":0.8,"left":true}]`。扩展须核实来源窗口的归属。宿主只移动自己的角色窗口。

验收时使用独立的 LOCALAPPDATA。执行 `HaiyuePet.exe --extension-test sample` 验证握手和轮询，追加指令和预期动作名可验证连续 12 次状态响应。此命令会实际启动已注册的程序。

异步工具测试在命令后加 `--until-idle`。探针要求至少观察到一次活动状态，然后等待空闲，最长 42 秒，输出最后一条通知。测试仍需检查最终通知是否符合预期。

## 可选的后台收件统计 desktop.inbox/v1

支持这个协议的扩展与当前前台扩展可以同时运行。宿主保留三条指令，扩展 ID 用 sample 示意。

- `/sample 后台监听 alpha,beta` 显式启动。一次限一个扩展、1 至 6 个不重复的项目代号，逗号可用中英文。代号限 1 至 64 个 UTF-8 字节，字符可用字母、数字、短横线、下划线和点。
- `/sample 后台状态` 查看最近的项目计数。也可以在「能力插件」菜单查看数量和状态。
- `/sample 停止后台监听` 结束整个订阅。要换项目列表，先停止再启动。切换角色、项目、更新扩展或退出都会结束会话。前台切换不影响这个通道。停止前台扩展和停止后台监听分别处理。

宿主为后台通道单独校验同一份注册记录和程序摘要，使用 `--stdio --inbox` 启动新进程。初始化 grants 顺序为 `["inbox.counts","actor.scope"]`，服务声明为 `["desktop.inbox/v1"]`，请求方法为 `desktop.inbox`。旧扩展握手失败时不降级到普通命令。下列 JSON 是方法的参数和示例结果。

```json
{"op":"subscribe","scope":"whale/fixture","projects":["alpha","beta"]}
{"items":[{"project":"alpha","waiting":2,"latest":17},{"project":"beta","waiting":0,"latest":0}]}
```

```json
{"op":"poll","scope":"whale/fixture"}
{"items":[{"project":"alpha","waiting":3,"latest":18}]}
```

首次响应必须完整覆盖所选项目。之后每约一秒复核，撤销或过期的项目从响应移除，不得重新添加。空列表结束会话。waiting 为 0 至 100，latest 为当前待取消息中最大的正整数编号，空时为 0。编号递增触发提醒。客户端不接受正文、自由提示、动画或其他字段。宿主渲染提醒，临时结果与聊天记录隔离。遇临时锁可单独返回 `{"busy":true}`，宿主按 250 毫秒间隔重试，连续五次繁忙后停止。注册失效、服务断线、参数不匹配或作用域变更不会自动重连。

扩展必须自己复核当前角色、项目、接收权限和原授权身份。收件统计不能导致取件或确认。通道对原生扩展没有系统级沙箱效果，请仅安装可信版本。

## 可选的回复导出通道

自 0.42.0 起，可在已注册扩展旁提供同名的 `<id>.reply` 文件。只读本机数据，打开草稿时不启动扩展。该文件为 UTF-8 JSON，最多 8192 字节。id、version 和 sha256 必须和注册记录一致。版本号使用 1 至 32 个 ASCII 字母、数字或 . _ + -。示例如下。

~~~json
{
  "api": 1,
  "id": "sample",
  "version": "1.0.0",
  "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
  "formats": [
    {"id":"notes","label":"会议记录","description":"写入新的本机文件。","limit":12000}
  ]
}
~~~

每个扩展提供 1 至 8 种格式。格式 ID 唯一，遵循扩展 ID 的字符限制。label 最多 20 个字符，description 最多 52 个字符。允许的标点与字符详见 [safe_label](src/extensions/export.rs)。limit 按 UTF-8 正文字节数计算，最大 48000。卸载时请同时删除自己持有的格式记录。旧版宿主仅读取 .json 注册文件。旧版扩展在版本或摘要不匹配时不会获得回复。

用户在本机核对后点击「确认生成」，宿主重新检查草稿、作用域和注册，另启 `--stdio --export-reply` 进程。initialize 的 grants 按顺序为 reply.explicit、actor.scope、artifact.create。唯一提供项为 `{"name":"desktop.export","major":1,"method":"desktop.export"}`。完成握手后再检查绑定。请求和回执示例如下。

~~~json
{"jsonrpc":"2.0","id":"2","method":"desktop.export","params":{"scope":"whale/fixture","format":"notes","title":"周会","body":"记录内容"}}
{"jsonrpc":"2.0","id":"2","result":{"notice":"本机文件已生成"}}
~~~

只允许一次尝试。标题去首尾空白，最多 128 个 UTF-16 单元，不含竖线或控制符。正文按 LF 换行。禁止解析为命令、外发内容、接收任意输出路径或借机请求更多权限。回执只接受非空 notice，最多 8192 字节。调用超时 20 秒，不自动重发。进程与前台命令、后台收件统计相互独立。角色切换丢弃旧回执，已写出的文件仍可能存在。导出程序以当前用户权限运行，审核安装时须确认其实际行为。

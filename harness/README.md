# Haiyue Pet for DeepSeek Harness

Windows x64，Node.js 24.9+，Cordis 4.1.0，DeepSeek Harness 0.2.2-rc.5。使用宿主已有的 `sessions`、`tools`、`approval` 服务。宿主负责启动模型、工具执行器和审批界面。插件只读取当前用户的 Pet 监听地址并连接本机命名管道。

## 接入已有的 Harness

在宿主工程用 npm 安装随附的 haiyue-pet-harness-0.4.0.tgz。先挂载已有的 Harness 服务，再将插件挂到需要观察的宿主作用域。以下例子假设 ctx 是现有 Cordis 上下文。

```js
import {createPetPlugin, manifest} from '@haiyue/pet-harness';

const fiber = ctx.plugin(createPetPlugin({
  project: 'demo',
  request: {
    ...manifest,
    permissions: ['events.turn','events.tool','events.approval','present.wave']
  }
}));
await fiber;
// 停用时释放该插件所拥有的监听、工具、连接和计时器。
await fiber.dispose();
```

省略 request 时启用三个事件权限与三项表现工具。限制授权时只注册对应工具。工具为 pet_say、pet_wave、pet_point。调用前必须从宿主获得本次 allowed-once。accepted 仅表示桌宠已接收请求，不能代替任务验收。未挂载审批服务、桌宠未上线、超时、取消及拒绝时不能显示。支持同一用户的本机可信宿主，不能把 Node 插件当成恶意代码的安全沙箱。

## 独立测试

发布包内的 harness 目录另含开发依赖锁和演示。使用 PowerShell 进入该目录。已安装依赖时省略第一行。模型响应由本地 HTTP 服务给出，不需要 API 密钥。

```powershell
npm ci --ignore-scripts
npm test
npm run demo
npm run demo -- --desktop
```

默认演示使用隔离的接收器和脚本审批，启动与卸载 20 次。最后一条命令连接已经启动的 M04 桌宠，审批提示中只有输入小写 y 才会允许一次。窗口中的提示和箭头不操作电脑。

## AIStudio

通过 `@haiyue/pet-harness/studio` 的 studioPet 创建 StudioPluginDefinition，加入已有 profile。bind(owner, api) 由宿主提供，返回清理函数。将 api.tools 纳入本轮已授权工具列表，把来自原 transport 的 turn-start 和 turn-end 传给 api.observe。只对允许的 Pet 工具调用 api.dispatch(event, signal)，将返回值作为工具结果交还原 transport。approve(request, signal) 需调用宿主本次审批，默认拒绝。请勿创建第二个根或并行启动第二个 transport。

独立适配示例见随附源码 check-studio.mjs。该测试使用已构建的公开包导出、测试专用根和本地模型响应，关闭时验证资源归零。不会修改已安装的 AIStudio、权限策略或默认工具清单。

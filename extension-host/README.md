# @wencode/extension-host-webview

WenCode Webview 子系统的 **Node.js Extension Host 兼容层**。它把 VS Code Webview API
（`createWebviewPanel` / `WebviewPanel` / `WebviewView` / `WebviewViewProvider` /
`WebviewPanelSerializer` 等）映射为 `webview-host` 的 JSON-RPC over stdio 协议，
使扩展可以在 Node.js 环境中以与 VS Code 接近的语义驱动原生 Webview。

```text
Extension Host (Node.js)
  └─ WebviewApi / WebviewHostClient     本包
       │  stdio: Content-Length + JSON 帧
       ▼
webview-host（Rust）── webview-core ── 平台后端（WebView2 / WebKitGTK / WKWebView / CEF）
```

包内置 TypeScript 类型声明（`src/index.d.ts`，通过 `package.json` 的 `types`/`exports`
暴露），TypeScript 扩展项目无需额外安装 `@types/vscode` 即可获得本包接口的补全与类型检查。

## 模块

| 文件 | 职责 |
|---|---|
| `src/frame.js` | `Content-Length` 分帧编码/增量解码（UTF-8 字节长度、16KB 头/32MB 帧上限） |
| `src/rpc.js` | JSON-RPC 请求、通知、超时、关闭传播（`RpcConnection` / `RpcError`） |
| `src/host-client.js` | 启动/关闭 `webview-host` 子进程并封装协议方法（`WebviewHostClient`） |
| `src/uri.js` | `Uri` 与 `asWebviewUri` 路径编码（与 Rust `ResourceMapper` 完全一致） |
| `src/options.js` | `WebviewOptions` / 面板选项校验与字段映射 |
| `src/webview.js` | VS Code `Webview` 对象：`html`、`options`、`postMessage`、`onDidReceiveMessage` |
| `src/panel.js` | `WebviewPanel`：`title`、`iconPath`、`reveal`、`dispose`、视图状态事件 |
| `src/view.js` | `WebviewView`：`visible`、`show`、`onDidChangeVisibility`、取消令牌 |
| `src/api.js` | `WebviewApi` 及 `window` 命名空间 |
| `src/event.js` | `Disposable` 与事件函数 |

## 快速开始

```js
const { WebviewHostClient, WebviewApi, Uri } = require('@wencode/extension-host-webview');

const host = WebviewHostClient.spawn({
  hostPath: 'path/to/webview-host', // 由 IDE 分发
  backend: 'auto',
  extensionId: 'publisher.extension',
  extensionPath: __dirname,
});

await host.capabilities(); // 同步 config.scheme 等宿主能力

const api = new WebviewApi(host, {
  extensionId: 'publisher.extension',
  extensionPath: __dirname,
});

const panel = api.window.createWebviewPanel(
  'catCoding',
  'Cat Coding',
  { viewColumn: 1, preserveFocus: false },
  {
    enableScripts: true,
    retainContextWhenHidden: true,
    localResourceRoots: [Uri.file(__dirname)],
  },
);

panel.webview.html = `<!doctype html>
<script src="${panel.webview.asWebviewUri(Uri.file(__dirname + '/media/main.js'))}"></script>`;
panel.webview.onDidReceiveMessage((message) => {
  if (message.type === 'ready') panel.webview.postMessage({ type: 'pong' });
  if (message.type === 'close') panel.dispose();
});

// 扩展退出时：
await api.dispose();
await host.close();
```

`WebviewHostClient.spawn` 需要可执行的 `webview-host` 路径；`config` 对象会写入临时
`config.json`（`--config <path>`），进程退出后自动清理。宿主 stderr 可通过
`onStderr` 实时获取或 `host.stderr` 读取尾部 8KB。

## 提供的 VS Code 风格 API

### `api.window`

- `createWebviewPanel(viewType, title, showOptions, options)`：同步返回 `WebviewPanel`，
  创建请求在内部队列异步执行。
- `registerWebviewPanelSerializer(viewType, serializer)`：返回 `Disposable`。
  `serializer.deserializeWebviewPanel(panel, state)` 会被调用。
- `registerWebviewViewProvider(viewType, provider, options)`：返回 `Disposable`。
- `createWebviewView(viewType, params)`（WenCode 扩展入口）：调用
  `resolveWebviewView`，创建宿主 Webview 并解析 provider。
- `restoreWebviewPanel(serialized)` / `restoreWebviewPanels(list)`（WenCode 扩展入口）：
  从 `panel.serialize()` 结果恢复面板；未注册序列化器的 `viewType` 在批量恢复时被跳过。

### `Webview`

- `html`（get/set）、`options`（get/set）、`cspSource`
- `postMessage(message)`：返回 `Promise<boolean>`；不可 JSON 序列化、已销毁或 Webview
  尚未启用脚本时返回 `false`（实际投递结果以宿主回复的 `{ delivered }` 为准）。
- `onDidReceiveMessage`、`asWebviewUri(localResource)`
- `onDidChangeLoadState` / `loadState`（WenCode 扩展，用于加载错误诊断）

`webview.options` 以对象方式设置时，**只更新 Webview 选项**；`panel.options` 设置
`enableFindWidget` / `retainContextWhenHidden`。`webview.options` 缺省
`localResourceRoots` 为 `[extensionPath]`，`enableScripts` 缺省为 `false`，与 VS Code 一致。

### `WebviewPanel`

- `webview`、`viewType`、`viewColumn`、`visible`、`active`、`title`、`iconPath`
- `options`（`enableFindWidget` / `retainContextWhenHidden`）
- `onDidDispose`（`dispose()` 或宿主通知时只触发一次）
- `onDidChangeViewState`（宿主 `webview/didChangeViewState` 通知触发；参数
  `{ webviewPanel, active }`）
- `reveal(viewColumn?, preserveFocus?)`、`dispose()`
- `serialize()` / `state`（WenCode 扩展）

### `WebviewView`

- `webview`、`viewType`、`title`、`visible`、`description`
- `onDidChangeVisibility`（宿主 `webview/didChangeViewState` 更新 `visible` 时触发）
- `onDidDispose`、`show(preserveFocus?)`、`dispose()`（WenCode 扩展）
- `resolveWebviewView(view, { state }, token)` 注入的取消令牌在视图销毁时会取消。

## 宿主协议方法

所有 Webview 级请求都自动附带当前 `extensionId`，由 Rust 宿主校验归属，杜绝不同扩展
或面板之间的消息/资源越权。

| 方法 | 说明 |
|---|---|
| `webview/create` | 创建 Webview（`id/label/parent/bounds/options/html/visible`） |
| `webview/setHtml` | 设置 HTML（`html` 为字符串或 `{html, base}`） |
| `webview/postMessage` / `webview/message` | 双向消息（请求返回 `{delivered}`，宿主推送通知） |
| `webview/show` / `webview/hide` / `webview/focus` | 显示/隐藏/聚焦 |
| `webview/setBounds` / `webview/setOptions` | 几何与选项更新 |
| `webview/navigate` / `webview/reload` / `webview/evaluate` | 导航控制 |
| `webview/dispose` / `webview/list` / `webview/info` | 生命周期与查询 |
| `panel/update` / `panel/reveal` | 面板标题、图标、显示 |
| `view/setVisibility` | 视图可见性 |
| `extension/dispose` | 释放扩展的全部 Webview |
| `host/capabilities` / `host/shutdown` | 能力查询与优雅关闭 |

宿主推送通知：`webview/message`、`webview/loadState`、`webview/documentTitle`、
`webview/didChangeViewState`、`webview/didDispose`、`webview/navigationBlocked`、
`webview/openExternal`、`webview/processFailed`。

## 安全边界

- 本层不直接访问文件系统；`asWebviewUri` 仅做与 Rust 一致的纯路径编码，
  `localResourceRoots` 白名单与 CSP 由宿主在加载资源时强制校验。
- `postMessage` 仅传递 JSON 数据；不向 Rust 暴露任意宿主能力。
- 未注册的 `viewType`、非法 `id`、循环引用消息等都会在 Node 侧被拒绝并返回明确的错误。

## 与 VS Code 语义的已知差异

- `WebviewHtmlOptions` 的 `{html, base}` 模式受 Rust `HtmlPayload` 支持；本层 `setHtml`
  支持 `base` 可选参数，`webview.html` 属性本身与 VS Code 一样只接受字符串。
- `registerWebviewViewProvider` 的 `retainContextWhenHidden` 目前在面板/视图两侧统一
  映射到 `WebviewOptions.retainContextWhenHidden`（由平台后端尽力实现）。
- 面板/视图的默认可见性：面板默认 `visible/active = true`（创建即显示）；视图默认
  `visible = false`，由宿主 `didChangeViewState` 驱动。
- 宿主拒绝 `webview/create` 时，面板/视图在本地会被标记为销毁并触发 `onDidDispose`。

## 示例

`examples/basic.js` 是一个最小端到端示例（创建面板、注入 `acquireVsCodeApi` 页面脚本、
双向消息、`setState`）：

```bash
node examples/basic.js path/to/webview-host auto
```

示例运行 30 秒后自动销毁面板并关闭宿主进程。

## 运行测试

依赖 Node.js ≥ 18：

```bash
npm test
```

脚本会以独立进程依次运行 `test/` 下的测试文件，避免部分沙箱环境下
`node --test test/` 启动子进程被拒绝的问题。也可逐个运行：

```bash
node test/frame.test.js
node test/rpc.test.js
node test/host-client.test.js
node test/webview-api.test.js
```

# @wencode/extension-host-webview

WenCode 的 Node.js **扩展宿主主通路**与 **Webview 兼容层**。

扩展主通路已接入 Rust 原生 IDE：IDE 启动 Node 进程，宿主发现并激活扩展、执行命令，
再把文本插入与消息通知回传给编辑器。它只实现一套很小的 `vscode` API 子集，
不是完整的 VS Code Extension Host。另一个独立支路把 VS Code Webview API
（`createWebviewPanel` / `WebviewPanel` / `WebviewView` / `WebviewViewProvider` /
`WebviewPanelSerializer` 等）映射到 `webview-host` 的 JSON-RPC over stdio 协议。

```text
wencode-ide（egui）── 扩展侧栏 / 命令面板
  │ stdin/stdout: Content-Length + JSON-RPC 2.0
  ▼
extension-host.js ── 按清单发现/激活 ── require('vscode') 的最小 API

Webview 支路（独立兼容层）：
Extension Host (Node.js)
  └─ WebviewApi / WebviewHostClient     本包
       │  stdio: Content-Length + JSON 帧
       ▼
webview-host（Rust）── webview-core ── 平台后端（WebView2 / WebKitGTK / WKWebView / CEF）
```

包为既有 Webview 客户端提供 TypeScript 类型声明（`src/index.d.ts`，通过
`package.json` 的 `types`/`exports` 暴露）。扩展运行时的 `vscode` API 由宿主按扩展隔离注入，
不依赖 `@types/vscode` 才能运行。

## 扩展主通路（IDE 实际接入）

`wencode-ide` 启动时运行 `node extension-host/src/extension-host.js`，之后通过标准输入输出
交换 `Content-Length` 分帧的 JSON-RPC 2.0 消息；`stderr` 与宿主重定向的 `console.log`
仅作诊断，不混入协议。IDE 打开扩展侧栏或按 `Ctrl+Shift+P` 输入扩展命令名即可使用。
仓库自带的 `extensions/wencode.sample-tools` 是可直接运行的样例：激活后在编辑器插入
当前时间或显示欢迎通知。

### 发现扩展与启动参数

宿主扫描以下位置的**直接子目录**，每个目录需有 `package.json`（无效清单记到 stderr 并跳过）：

1. 内置目录：默认是仓库的 `extensions/`，可用 `--builtin-dir` 改写或 `--no-builtin` 关闭；
2. `--extensions-dir <dir>`（可重复）指定的额外目录；IDE 从环境变量
   `WENCODE_EXTENSIONS_DIRS` 读取这些目录，多个路径使用操作系统的路径列表分隔符；
3. 工作区下的 `.wencode/extensions`；
4. 用户目录下的 `.wencode/extensions`（`--no-user-extensions` 可关闭）。

同一 id 先扫描到的目录优先。id 为 `<publisher>.<name>`，清单没有 publisher 时就是 `name`。
IDE 默认在 `PATH` 中查找 `node`；`WENCODE_NODE` 可指定 Node.js ≥ 18 的可执行文件。
宿主脚本按当前目录、可执行文件祖先目录和源码根目录查找，也可用
`WENCODE_EXTENSION_HOST` 指向脚本。用其他目录启动已构建的 IDE 时，相应设置这些环境变量。

完整 CLI：

```text
node extension-host/src/extension-host.js [--workspace <dir>] [--extensions-dir <dir>]...
  [--builtin-dir <dir>] [--no-builtin] [--no-user-extensions] [--help]
```

`--workspace` 除加入上面的工作区扩展目录外，也是 `vscode.workspace.workspaceFolders`
的来源。IDE 切换工作区会重启宿主；退出或通信出错时侧栏显示原因，点右上角刷新可重试。

### 清单、激活与命令

```json
{
  "name": "hello",
  "publisher": "acme",
  "version": "0.1.0",
  "displayName": "Hello",
  "main": "./extension.js",
  "activationEvents": ["onCommand:acme.hello"],
  "contributes": {
    "commands": [{ "command": "acme.hello", "title": "打招呼", "category": "Acme" }]
  }
}
```

扩展入口导出 `activate(context)` / 可选 `deactivate()`。声明 `*` 或 `onStartupFinished`
的扩展在宿主启动时激活；IDE 的激活按钮、命令面板或扩展侧栏执行命令则会按需激活所属扩展。
清单的 `contributes.commands` 是 IDE 展示的命令来源；只有扩展实际调用
`vscode.commands.registerCommand` 注册后命令才可执行。重新激活失败后可重试；停用时宿主
逆序调用 `deactivate` 并释放 `context.subscriptions`。`context` 提供 `subscriptions`、
`extensionPath`、`extensionUri`、`asAbsolutePath`、`extensionMode` 以及仅在宿主进程内存中
保存的 `globalState` / `workspaceState`（不落盘）。

```js
const vscode = require('vscode');
exports.activate = (context) => {
  context.subscriptions.push(vscode.commands.registerCommand('acme.hello', async () => {
    await vscode.editor.insertText('Hello from WenCode');
    vscode.window.showInformationMessage('已插入问候语');
  }));
};
```

### 运行时提供的最小 `vscode` API

| 命名空间 | 已提供 |
| --- | --- |
| `vscode.commands` | `registerCommand`（返回 Disposable）、`executeCommand`、`getCommands` |
| `vscode.window` | `showInformationMessage` / `showWarningMessage` / `showErrorMessage`：只发送文本通知，忽略通知按钮参数，返回 `Promise<undefined>`；`setStatusBarMessage(text)` 同样只发一条信息通知，返回空操作的 `Disposable` |
| `vscode.workspace` | `workspaceFolders`（无工作区时为 `[]`）、`rootPath`、`asRelativePath(pathOrUri)` |
| `vscode.editor` | **WenCode 非标准扩展**：`insertText(text)` 请求在主窗口当前可写编辑器的光标处插入文本，返回 `Promise<boolean>`；`true` 只表示通知已发出，没有活动编辑器或编辑器只读时 IDE 会提示失败 |
| 其他 | `vscode.version`（`1.0.0-wencode`）、`vscode.Uri`、`vscode.Disposable` |

目前**没有**完整的 `TextDocument` / `TextEditor` / `WorkspaceEdit`、文件系统、快速选择、输入框、
菜单与键绑定贡献、状态栏图标，也没有从 `require('vscode')` 创建 Webview 的接口。扩展入口
本身是运行在普通 Node 进程中的代码，可直接使用 Node 内置模块；没有沙箱、权限声明或签名校验。

### 扩展主通路协议

请求：

| 方法 | 参数 → 结果 |
| --- | --- |
| `host/capabilities` | 返回 `{protocolVersion: 1, version, capabilities: {extensions, commands, editorInsert, commandNotifications}}` |
| `extensions/list` | 返回 `{extensions: descriptor[]}`，包含 `id/publisher/name/version/displayName/description/status/error/activationEvents/commands` |
| `extension/activate` | `{extensionId}` → `{extension: descriptor}`；失败时 descriptor 状态为 `failed` 并带 error |
| `command/execute` | `{command, args?}` → `{ok: true, result}`；缺少处理器返回错误，宿主会按需激活贡献该命令的扩展 |
| `host/shutdown` | 依次停用已激活扩展并返回 `{ok: true}`，随后关闭连接、结束进程 |

通知（宿主 → IDE）：`extension/didChange`（`{extension: descriptor}`，状态变化）、
`host/notify`（`{level: 'info'|'warning'|'error', message}`）、`editor/insertText`（`{text}`）。
未知请求返回 JSON-RPC `METHOD_NOT_FOUND`，参数或命令执行错误返回结构化 JSON-RPC error。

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
| `src/extension-host.js` | 主通路宿主：发现清单、激活/停用、命令分发、通知与 CLI |
| `src/extension-api.js` | 按扩展隔离的 `require('vscode')` 最小 API 与内存 Memento |
| `src/index.js` | 包导出（同时包含 Webview 客户端与 `ExtensionHost`） |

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

## Webview 宿主协议方法（Webview 支路）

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


## 扩展商店与安装

- 默认扩展商店为 Open VSX，可通过环境变量 `WENCODE_MARKETPLACE=marketplace` 切换到 Microsoft Marketplace；`WENCODE_MARKETPLACE_URL` 可覆盖 Open VSX 基地址。
- 新增 RPC 方法：
  - `gallery/search`：参数 `{ query, pageSize?, offset? }`，返回归一化扩展列表。
  - `extension/install`：参数 `{ extensionId, version? }`，下载 VSIX 并解压安装到安装目录，返回新扩展 descriptor。
  - `extension/uninstall`：参数 `{ extensionId }`，仅允许卸载安装目录内的扩展。
- CLI 新增 `--install-dir`；默认安装目录为 `~/.wencode/extensions`（或 `WENCODE_EXTENSIONS_INSTALL_DIR`）。
- 安装实现不依赖第三方 npm 包：使用 Node 内置 `fetch` 下载、纯 JS 解析 ZIP/VSIX，并做路径穿越/大小限制校验。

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
node test/extension-host.test.js
```

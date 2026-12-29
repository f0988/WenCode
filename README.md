# WenCode

WenCode 是一个**实验性的原生 IDE 外壳**：用 Rust 的 egui 立即模式自绘界面，并带有一个最小可用的 Node.js 扩展宿主。

当前由三部分构成：
1. `wencode-ide` / `wencode-ide-core`：egui 自绘的编辑器外壳（标签页、资源管理器、搜索、命令面板、输入状态机），以及扩展侧栏和宿主会话；
2. `extension-host` + `extensions/`：已接入 IDE 的扩展主通路——发现扩展、按需激活、命令贡献、消息通知和向当前编辑器插入文本；
3. `webview-*` 与 `extension-host` 的 `WebviewApi`：仍独立的 Webview 兼容层实验，尚未接入上述扩展主通路。

“兼容 VS Code 扩展生态”“高性能”目前只是**目标**，不是已经达到的能力。扩展主通路只实现最小 `vscode` API 子集，详见下文 [实现现状与已知限制](#实现现状与已知限制)。


---

## 快速开始

### 环境要求

- Rust 工具链 **1.89 及以上**（编辑内核 `cosmic-text` 0.19 的最低要求）
 - Node.js **18 及以上**，用于运行扩展宿主；Windows / Linux / macOS 均可从源码启动。


### 主要第三方库

| 库 | 用途 |
| --- | --- |
| `eframe` / `egui` | 跨平台窗口、GPU 自绘与输入事件 |
| `cosmic-text` | 文本编辑内核（行缓冲、编辑操作与变更式撤销重做） |
| `syntect`  | TextMate 语法解析与 VS Code Dark+ 配色 |
| `egui-notify` | 右下角通知提示 |
| `notify`  | 工作区文件监视，磁盘变化自动刷新 |
| `fuzzy-matcher`  | 命令面板 / 快速打开的 Skim 模糊匹配 |
| `rfd`  | 原生文件 / 文件夹对话框 |
| Codicon  | VS Code 官方图标（MIT） |


## 实现现状与已知限制

下表按静态代码快照如实列出各部分的完成度（✅ 可用外壳、◐ 部分实现、⬜ 占位 / 规划中）。

| 能力 | 状态 | 说明 |
| --- | --- | --- |
| 编辑器外壳、标签页、布局、输入状态机 | ✅ | `crates/wencode-ide-core/src/app.rs` + `crates/wencode-ide/src/render.rs` |
| 文本编辑、撤销重做、行编辑、选区 | ◐ | 基于 `cosmic-text` 编辑内核（`Editor` 缓冲与基于变更的撤销重做，最多 300 条变更 / 48 MB）；文档对外仍提供按行接口，高亮与渲染尚未直接复用内核布局 |
| 语法高亮 | ◐ | `syntect` 逐行缓存，不是增量 / 语义高亮 |
| 资源管理器文件树 | ◐ | 懒加载，`MAX_DIR_ENTRIES = 2000` 截断 |
| 全文搜索 | ◐ | 同步遍历，有文件数 / 大小 / 匹配数上限；忽略规则见 `workspace.rs` |
| 文件编码 | ◐ | 可读写 UTF-8 / UTF-8 BOM / UTF-16 LE / UTF-16 BE，保存时按原编码写入同目录临时文件并原子重命名；其它编码（如 GBK）以只读方式打开并提示，避免写回损坏原文件 |
| 扩展侧栏 / 扩展激活 / 命令贡献 | ◐ | 侧栏读取真实宿主中的扩展，显示状态、错误、激活/重试按钮及 `contributes.commands`；命令同时在命令面板列出并可执行。只支持清单命令贡献，不是完整贡献点系统 |
| 扩展宿主与 IDE 主程序的调用链 | ✅ | `crates/wencode-ide/src/app_ui.rs` 启动 Node 宿主并管理 stdio 线程，`crates/wencode-ide-core/src/host_link.rs` 负责 Content-Length JSON-RPC 会话；支持启动握手、扩展列表/激活/命令执行、通知、失败显示与刷新重试、切换工作区后重启 |
| 终端 / 问题 / 输出 / 调试面板 | ⬜ | 标签页为占位提示，未接入真实 shell、LSP 或 DAP |
| Webview 兼容层（`webview-*` / `WebviewApi`） | ◐ | 独立于扩展主通路的兼容层，仅覆盖 Webview 相关 API，尚未接入 IDE 的扩展侧栏或 Webview 面板 |
| 扩展安全模型 | ◐ | Webview 侧有 CSP、`localResourceRoots`、归属校验；扩展主通路运行在普通 Node 进程中，无沙箱、权限声明与签名校验 |
| 设置持久化、多窗口、远程开发、国际化 | ⬜ | 界面文案为硬编码中文；扩展的 Memento 也仅保存在宿主内存中 |
| 构建与发布工程化 | ⬜ | 无 CI 流水线、安装器、签名与发布包；扩展宿主依赖仓库内的 Node.js 脚本和系统 Node.js |

已知限制：

- 核心状态机 `crates/wencode-ide-core/src/app.rs` 仍是单体模块（输入事件、资源管理器、搜索、面板混在一起）；
  查找算法已拆到 `crates/wencode-ide-core/src/app_find.rs`，其余待继续按功能拆分。生产路径中只剩
  `crates/wencode-ide-core/src/syntax.rs` 主题回退处一处 `expect`（`syntect` 默认主题集为空时才会触发）。
- 扩展主通路目前只有最小 `vscode` API 子集：命令注册/执行、文本消息通知、工作区路径，以及
  非标准的 `vscode.editor.insertText(text)`（写入当前可写编辑器）。不支持完整编辑器 API、
  菜单/快捷键贡献，或从 `require('vscode')` 创建 Webview。扩展以普通 Node 进程权限运行。
- IDE 通过系统 `node`（或 `WENCODE_NODE`）启动仓库中的 `extension-host/src/extension-host.js`；
  可从工作目录、可执行文件祖先或源码路径查找脚本，也可用 `WENCODE_EXTENSION_HOST` 指定。
  额外扩展目录由 `WENCODE_EXTENSIONS_DIRS` 指定；切换工作区会重启宿主，扩展内存状态不保留。
- 搜索与目录读取是同步模型，会占用 UI 线程；大仓库下结果可能被上限截断。
- `crates/webview-cef` 只是预留接入层，没有真实 CEF 集成。

## 扩展主通路

```text
wencode-ide（egui）── 扩展侧栏 / 命令面板 / 活动编辑器
  │ stdin/stdout：Content-Length 分帧 + JSON-RPC 2.0
  ▼
Node.js extension-host/src/extension-host.js
  └─ 读取 package.json → 按需激活 → 命令处理器里的 require('vscode') 最小 API
```

在仓库根目录运行 `cargo run -p wencode-ide -- .`，点击活动栏的扩展图标即可看到内置的
「WenCode 示例工具」。激活后从侧栏或 `Ctrl+Shift+P` 命令面板执行「WenCode 示例: 插入当前时间」，
文本会插入到当前编辑器光标处；若没有打开编辑器会收到提示。示例扩展位于
[`extensions/wencode.sample-tools`](extensions/wencode.sample-tools/package.json)，可作为编写的起点。

宿主扫描仓库内置 `extensions/`、`--extensions-dir` / `WENCODE_EXTENSIONS_DIRS` 指定的目录、
工作区的 `.wencode/extensions` 和用户目录的 `.wencode/extensions`。扩展清单通过
`contributes.commands` 贡献命令，通过 `activationEvents` 声明启动事件。IDE 启动时拉起 Node
宿主；停止、出错或切换工作区后按需重启，扩展侧栏右上角的刷新按钮可重新读取列表或重试。
协议、清单样例、最小 API 与限制见 [`extension-host/README.md`](extension-host/README.md)。



## Webview 子系统

WenCode 通过 **统一 Backend 抽象 + 平台原生浏览器引擎** 实现 VS Code Webview 能力，
使第三方扩展可以创建 HTML/CSS/JS 页面，同时保持原生性能与安全隔离。

```text
Extension Host（Node.js）
  └─ extension-host/  Webview API 兼容层（WebviewHostClient / WebviewApi）
       │  stdio: Content-Length 分帧 + JSON-RPC 2.0
       ▼
webview-host（Rust 宿主进程）
  └─ webview-core    WebviewManager / Backend Trait / 配置 / 协议 / 安全策略 / 资源映射
       └─ 平台后端
            Windows：webview-windows（WebView2）
            Linux：  webview-linux（WebKitGTK）
            macOS：  webview-macos（WKWebView + Objective-C shim）
            预留：   webview-cef（CEF 运行时探测与接入点）
```

### Crates 与包

| 路径 | 职责 |
|---|---|
| `crates/webview-core` | 统一 `WebviewBackend` / `Webview` Trait、`WebviewManager`、配置、IPC 命令/事件、安全策略、`localResourceRoots` 与自定义 scheme 资源映射、VS Code 页面 shim |
| `crates/webview-vscode` | VS Code Webview API 语义映射：生命周期/视图状态、面板序列化状态、`window` 命名空间方法表、`acquireVsCodeApi` 页面脚本 |
| `crates/webview-host` | 可执行宿主进程：stdio JSON-RPC 服务、后端选择、平台主线程驱动（macOS 使用 `NSApplication` 主循环） |
| `crates/webview-windows` | WebView2 后端：专用 UI 线程消息泵、COM 线程模型、`CoreWebView2Environment` 复用、运行时检测 |
| `crates/webview-linux` | WebKitGTK 后端：专用 GTK 线程主循环、`WebKitWebView` 嵌入、URI scheme 处理器、`v2_40` 异步 JS 求值 |
| `crates/webview-macos` | WKWebView 后端：主线程调度、`NSView` 宿主窗口、`WKNavigationDelegate` / `WKURLSchemeHandler` / `WKScriptMessageHandler`，C shim 由 `build.rs` 用 `cc` 编译 |
| `crates/webview-cef` | CEF 后端预留层：配置、运行时探测、`CefRuntime` 接入点（未提供真实 CEF 集成） |
| `extension-host` | Node.js ≥ 18 包 `@wencode/extension-host-webview`：扩展主通路宿主与最小 `vscode` API；Webview 支路的分帧传输、RPC、宿主客户端及 `Webview` / `WebviewPanel` / `WebviewView` / `WebviewPanelSerializer` / `WebviewViewProvider` 兼容层 |

详细协议、API 语义与用法见 [`extension-host/README.md`](extension-host/README.md)。

### 快速开始

先构建宿主进程（需要对应平台的浏览器引擎开发库）：

```bash
cargo build -p webview-host
```

然后由 Extension Host 启动并驱动（完整示例见 `extension-host/README.md`）：

```js
const { WebviewHostClient, WebviewApi, Uri } = require('@wencode/extension-host-webview');

const host = WebviewHostClient.spawn({
  hostPath: 'path/to/webview-host',
  backend: 'auto',
  extensionId: 'publisher.extension',
  extensionPath: __dirname,
});
await host.capabilities();
const api = new WebviewApi(host, { extensionId: 'publisher.extension', extensionPath: __dirname });
const panel = api.window.createWebviewPanel('hello', 'Hello', 1, {
  enableScripts: true,
  localResourceRoots: [Uri.file(__dirname)],
});
panel.webview.html = '<h1>Hello WenCode</h1>';
```

`webview-host` 支持 `--backend auto|windows|linux|macos|cef|mock` 与 `--config <path>`；
协议帧写入 stdout，日志写入 stderr。

### 安全模型

- **CSP**：支持扩展提供的 CSP 字符串与宿主默认策略；未显式开启脚本时页面脚本不会执行。
  注意：兼容模式会为 `script-src` 加入 `'unsafe-inline'`，安全强度低于严格模式。
- **localResourceRoots**：`asWebviewUri` 只做与 Rust 一致的路径编码，真实文件访问由宿主按
  扩展的根目录白名单与 Webview 归属校验，不允许目录穿越或跨扩展访问。
- **自定义 scheme**：本地资源通过 `wencode-webview://<webview-id>/<encoded-path>` 提供，
  仅注册给对应 Webview 的上下文。
- **来源与格式校验**：页面→宿主消息必须经过注入的 `acquireVsCodeApi` 桥接通道，宿主会校验
  Webview 归属、消息大小与 JSON 结构；扩展→Webview 消息按 `extensionId` + Webview `id` 路由，
  防止串线。
- **导航与外部链接**：导航策略会拦截不允许的跳转并通知扩展；外部链接交由宿主决定是否用
  系统浏览器打开。
- **权限请求**：默认拒绝 Web 权限请求，仅按策略放行。
- **宿主能力隔离**：不向页面暴露任意原生/宿主接口，页面只拥有 `postMessage` 与消息事件。
- **尚缺**：扩展沙箱、权限声明与协商、扩展签名校验，以及端到端的安全测试证据；
  扩展宿主运行在与用户同等权限的 Node 进程中。

### 平台说明

- **Windows**：使用 WebView2 Evergreen Runtime；运行时缺失时宿主返回明确错误，不会回退到
  其他后端。环境复用与 UI 线程消息泵由 `webview-windows` 管理。
- **Linux**：使用 WebKitGTK（`webkit2gtk` crate 开启 `v2_40`）；需要 GTK 3 与 WebKitGTK 4.1
  开发库。GTK 主循环运行在专用线程，跨线程调用通过 glib 主上下文调度。
- **macOS**：AppKit 要求 UI 在主线程，`webview-host` 在主线程运行 `NSApplication` 事件循环，
  Tokio 运行时与 JSON-RPC 服务位于后台线程；需要 Xcode Command Line Tools 编译 Objective-C shim。
- **CEF**：预留后端，支持运行时探测与配置，尚未集成真实 CEF 进程。

### 生命周期与性能

- 按需创建 Webview；隐藏时根据 `retainContextWhenHidden` 决定挂起或保留上下文。
- 平台侧复用浏览器环境（如 WebView2 Environment、WebKit 上下文），避免重复初始化。
- 宿主对 HTML / 选项更新与消息投递走异步队列，避免阻塞 IDE 主 UI 线程。
- `webview` 销毁时释放原生资源并通知扩展 `onDidDispose`；扩展退出时宿主统一回收所有实例。

### 测试

扩展宿主与 Webview 兼容层测试（不需要编译 Rust，Node.js ≥ 18）：

```bash
npm test --prefix extension-host
```

Rust 侧测试（需要可用的平台开发环境与编译授权）：

```bash
cargo test --workspace --all-targets --locked
```

扩展宿主的单元与主通路测试会覆盖真实的 stdio 子进程；若当前沙箱禁止创建带管道的子进程，
该项会自动跳过，其余测试仍会运行。原生 GUI 仍需要对应平台的构建环境与图形会话。

## 许可证

本项目采用 `MIT OR Apache-2.0` 双许可协议。内嵌的 Codicon 图标字体来自 [VS Code Codicons](https://github.com/microsoft/vscode-codicons)，遵循 MIT 许可。

# WenCode

WenCode 是一个**实验性的原生 IDE 外壳**：用 Rust 的 egui 立即模式自绘界面来模仿 VS Code 的外观与交互。

> 当前定位说明（重要）：本仓库目前是**早期原型**，由两套尚未接通的部分组成——
> 1. `wencode-ide` / `wencode-ide-core`：egui 自绘的编辑器外壳（标签页、资源管理器、搜索、命令面板、输入状态机）；
> 2. `webview-*` / `extension-host`：独立的 Webview 与扩展宿主兼容层实验。
>
> “兼容 VS Code 扩展生态”“高性能”目前只是**目标**，不是已经达到的能力。
> 详细完成度见下文 [实现现状与已知限制](#实现现状与已知限制)。


---

## 快速开始

### 环境要求

- Rust 工具链 **1.89 及以上**（编辑内核 `cosmic-text` 0.19 的最低要求）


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
| 全文搜索 | ◐ | 后台线程执行（请求序号防过期结果），有文件数 / 大小 / 匹配数上限；忽略规则见 `workspace.rs` |
| 文件编码 | ◐ | 可读写 UTF-8 / UTF-8 BOM / UTF-16 LE / UTF-16 BE，保存时按原编码写入同目录临时文件并原子重命名；其它编码（如 GBK）以只读方式打开并提示，避免写回损坏原文件 |
| 扩展侧栏 / 扩展激活 / 命令贡献 | ⬜ | 侧边栏为静态展示层，未读取已安装扩展、未绑定贡献点 |
| 扩展宿主与 IDE 主程序的调用链 | ◐ | `crates/wencode-ide-core/src/host_link.rs` 接入了 JSON-RPC 2.0 桥接（Content-Length 分帧、请求序号、能力缓存）；`CommandId::FocusExtensions` 会发出 `host/capabilities`；`wencode-ide` 会懒启动 `webview-host`（`WENCODE_WEBVIEW_HOST` / 同目录 / PATH）、启动后自动握手探测能力、在扩展侧边栏显示连接/能力状态，并在退出时发送 `host/shutdown`；通过 stdio Content-Length 帧双向收发。扩展激活、贡献点与状态同步仍未实现 |
| 集成终端 | ◐ | `crates/wencode-ide-core/src/terminal.rs` 提供基于 PTY 的终端状态机；`wencode-ide` 负责进程启动、读写与渲染。问题 / 输出 / 调试控制台 / 端口面板仍为占位 |
| Webview 兼容层（`extension-host` + `webview-*`） | ◐ | 仅覆盖 Webview 相关 API；不含 `commands` / `workspace` / `window` 等核心 API |
| 扩展安全模型 | ◐ | 有 CSP、`localResourceRoots`、归属校验；无扩展沙箱、权限声明与签名校验 |
| 设置持久化、多窗口、远程开发、国际化 | ⬜ | 界面文案为硬编码中文 |
| 构建与发布工程化 | ◐ | 已添加 GitHub Actions CI（Linux/Windows/macOS 运行 `cargo test --workspace --all-targets --locked`，extension-host 运行 Node 测试）；仍无安装器、签名与发布包 |

已知限制：

- 核心状态机 `crates/wencode-ide-core/src/app.rs` 仍偏大，但已按职责拆分为同模块的多个文件（`app_types.rs` / `app_core.rs` / `app_terminal.rs` / `app_input.rs` / `app_actions.rs` / `app_tests.rs`，通过 `include!` 保持模块私有访问）；查找算法在 `app_find.rs`。生产路径中只剩 `crates/wencode-ide-core/src/syntax.rs` 主题回退处一处 `expect`（`syntect` 默认主题集为空时才会触发）。
- 主程序 `crates/wencode-ide` 不直接依赖 `webview-*`，也不启动 Node 扩展宿主；桥接状态机在
  `crates/wencode-ide-core/src/host_link.rs`（依赖 `webview-core` 的协议成员）。GUI 层已可懒启动
  `webview-host` 并通过 stdio Content-Length 帧收发 `host/capabilities` 等请求，但扩展激活、
  贡献点、Webview/扩展消息路由与状态同步仍未实现。
- 工作区搜索与文件夹打开/刷新已改为后台任务；但资源管理器展开单个目录时的懒加载仍是同步读取。大仓库下结果可能被上限截断。
- `crates/webview-cef` 只是预留接入层，没有真实 CEF 集成。
- 已配置 GitHub Actions CI（`cargo test --workspace --all-targets --locked` + extension-host Node 测试）；但不同平台/本地环境仍可能暴露构建或运行时问题。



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
| `extension-host` | Node.js ≥ 18 包 `@wencode/extension-host-webview`：分帧传输、RPC、宿主客户端、`Webview` / `WebviewPanel` / `WebviewView` / `WebviewPanelSerializer` / `WebviewViewProvider` 兼容层及单元测试 |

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

Node.js 兼容层测试（不需要编译 Rust）：

```bash
cd extension-host
node test/frame.test.js
node test/rpc.test.js
node test/host-client.test.js
node test/webview-api.test.js
```

Rust 侧测试（需要可用的平台开发环境与编译授权）：

```bash
cargo test -p webview-core
cargo test -p webview-vscode
```

> 说明：当前实现严格按任务要求未执行 Rust 编译；首次构建时 Cargo 可能会更新 `Cargo.lock`
> 以补全新引入的依赖解析结果。

## 许可证

本项目采用 `MIT OR Apache-2.0` 双许可协议。内嵌的 Codicon 图标字体来自 [VS Code Codicons](https://github.com/microsoft/vscode-codicons)，遵循 MIT 许可。

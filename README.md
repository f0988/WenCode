# WenCode

WenCode 是一个追求高性能的跨平台原生 IDE。界面与交互完全模仿 VS Code；目标是在保持原生性能的同时兼容 VS Code 扩展生态。


---

## 快速开始

### 环境要求

- Rust 工具链 **1.82 及以上**


### 主要第三方库

| 库 | 用途 |
| --- | --- |
| `eframe` / `egui` | 跨平台窗口、GPU 自绘与输入事件 |
| `syntect`  | TextMate 语法解析与 VS Code Dark+ 配色 |
| `egui-notify` | 右下角通知提示 |
| `notify`  | 工作区文件监视，磁盘变化自动刷新 |
| `fuzzy-matcher`  | 命令面板 / 快速打开的 Skim 模糊匹配 |
| `rfd`  | 原生文件 / 文件夹对话框 |
| Codicon  | VS Code 官方图标（MIT） |



## 许可证

本项目采用 `MIT OR Apache-2.0` 双许可协议。内嵌的 Codicon 图标字体来自 [VS Code Codicons](https://github.com/microsoft/vscode-codicons)，遵循 MIT 许可。

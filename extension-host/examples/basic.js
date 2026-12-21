'use strict';

/**
 * 最小示例：在 Node.js 中启动 webview-host 并创建一个 Webview 面板。
 *
 * 用法：
 *   node examples/basic.js <webview-host 可执行文件> [backend]
 */

const path = require('node:path');
const { WebviewHostClient, WebviewApi, Uri } = require('..');

const EXTENSION_ID = 'example.webview-demo';
const EXTENSION_PATH = __dirname;

async function main() {
  const hostPath = process.argv[2];
  const backend = process.argv[3] ?? 'auto';
  if (!hostPath) {
    console.error('用法：node examples/basic.js <webview-host 可执行文件> [backend]');
    process.exitCode = 2;
    return;
  }

  const host = WebviewHostClient.spawn({
    hostPath,
    backend,
    extensionId: EXTENSION_ID,
    extensionPath: EXTENSION_PATH,
  });

  try {
    const capabilities = await host.capabilities();
    console.log('后端能力：', JSON.stringify(capabilities.backend ?? {}, null, 2));

    const api = new WebviewApi(host, {
      extensionId: EXTENSION_ID,
      extensionPath: EXTENSION_PATH,
    });

    const panel = api.window.createWebviewPanel(
      'wencode.demo.hello',
      'Hello WenCode',
      { viewColumn: 1, preserveFocus: false },
      {
        enableScripts: true,
        retainContextWhenHidden: true,
        localResourceRoots: [Uri.file(EXTENSION_PATH)],
      },
    );

    panel.webview.onDidReceiveMessage((message) => {
      console.log('收到页面消息：', message);
      if (message && message.type === 'close') {
        panel.dispose();
      }
    });

    panel.webview.html = `<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Hello</title></head>
  <body>
    <h1>Hello WenCode</h1>
    <button id="send">发送消息</button>
    <pre id="log"></pre>
    <script>
      const vscode = acquireVsCodeApi();
      let count = 0;
      document.getElementById('send').addEventListener('click', () => {
        count += 1;
        vscode.postMessage({ type: 'click', count });
        vscode.setState({ count });
        document.getElementById('log').textContent = '已发送 ' + count;
      });
      window.addEventListener('message', (event) => {
        document.getElementById('log').textContent = JSON.stringify(event.data);
      });
      vscode.postMessage({ type: 'ready' });
    </script>
  </body>
</html>`;

    panel.webview.onDidDispose(() => {
      console.log('面板已销毁');
    });

    console.log('已创建面板：', panel.webview.id);

    // 演示一次扩展 → 页面消息。
    const delivered = await panel.webview.postMessage({ type: 'welcome' });
    console.log('欢迎消息是否投递：', delivered);

    // 示例运行 30 秒后自动清理；真实扩展由 IDE 生命周期决定。
    await new Promise((resolve) => setTimeout(resolve, 30_000));
    await api.dispose();
  } finally {
    await host.close();
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});

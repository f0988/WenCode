'use strict';

// 这是仓库自带的样例扩展：它走的是普通扩展的 require('vscode') 路径。
const vscode = require('vscode');

function localTimestamp(date) {
  const pad = (value) => String(value).padStart(2, '0');
  return [
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`,
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`,
  ].join(' ');
}

function activate(context) {
  context.subscriptions.push(vscode.commands.registerCommand('wencode.sample.insertTimestamp', async () => {
    const text = localTimestamp(new Date());
    await vscode.editor.insertText(text);
    vscode.window.showInformationMessage(`已插入当前时间：${text}`);
  }));

  context.subscriptions.push(vscode.commands.registerCommand('wencode.sample.showWelcome', () => {
    vscode.window.showInformationMessage('WenCode 示例扩展已激活：扩展宿主、命令贡献和通知通路均在工作。');
  }));
}

module.exports = { activate };

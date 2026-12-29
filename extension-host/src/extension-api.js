'use strict';

// 面向扩展进程内代码的最小 VS Code API 子集。它不是完整的 vscode 模块：
// 只提供主通路实际要实现的能力（命令、通知、插入文本、工作区路径）。
const path = require('node:path');
const Module = require('node:module');
const { Disposable } = require('./event');
const { Uri } = require('./uri');

const API_VERSION = '1.0.0-wencode';

let installedHook = null;
const providers = new Set();

/**
 * 让扩展里的 `require('vscode')` 得到本扩展专属的 API 对象。
 * 返回值释放后恢复原来的 Module._load（仅当没有其它宿主在使用时）。
 */
function installVscodeResolver(provider) {
  if (typeof provider !== 'function') throw new TypeError('provider 必须是函数');
  providers.add(provider);
  if (!installedHook) {
    const originalLoad = Module._load;
    const hook = function wencodeLoad(request, parent, isMain) {
      if (request === 'vscode') {
        const filename = parent && parent.filename;
        for (const candidate of providers) {
          const api = candidate(filename);
          if (api) return api;
        }
      }
      return originalLoad.call(this, request, parent, isMain);
    };
    installedHook = { originalLoad, hook };
    Module._load = hook;
  }
  return new Disposable(() => {
    providers.delete(provider);
    if (providers.size === 0 && installedHook && Module._load === installedHook.hook) {
      Module._load = installedHook.originalLoad;
      installedHook = null;
    }
  });
}

class Memento {
  constructor() {
    this._values = new Map();
  }
  get(key, defaultValue) {
    return this._values.has(key) ? this._values.get(key) : defaultValue;
  }
  update(key, value) {
    if (value === undefined) this._values.delete(key);
    else this._values.set(key, value);
    return Promise.resolve();
  }
  setKeysForSync() {}
  keys() {
    return Array.from(this._values.keys());
  }
}

function messageText(message) {
  if (typeof message === 'string') return message;
  if (message === undefined || message === null) return '';
  return String(message);
}

function createVscodeApi(host, extension) {
  const commandApi = {
    registerCommand(command, callback) {
      return host.registerCommand(extension, command, callback);
    },
    executeCommand(command, ...args) {
      return host.executeCommand(command, args).then((outcome) => outcome.result);
    },
    getCommands() {
      return Promise.resolve(Array.from(host.registeredCommandIds()));
    },
  };

  const notify = (level) => (message, ...items) => {
    const text = messageText(message);
    if (text.length > 0) {
      try {
        host.notify('host/notify', { level, message: text });
      } catch {
        // 连接已经关闭时不向扩展抛异常，与 VS Code 的通知语义保持一致。
      }
    }
    // 本项目暂未实现通知按钮；保留 VS Code 的 Promise 形状。
    return Promise.resolve(undefined);
  };

  const windowApi = {
    showInformationMessage: notify('info'),
    showWarningMessage: notify('warning'),
    showErrorMessage: notify('error'),
    setStatusBarMessage(text) {
      const value = messageText(text);
      if (value.length > 0) {
        try { host.notify('host/notify', { level: 'info', message: value }); } catch {}
      }
      return new Disposable(() => {});
    },
  };

  const editorApi = {
    // 非 VS Code 标准，是 WenCode 最小可用的文档写入通路。
    insertText(text) {
      const value = typeof text === 'string' ? text : messageText(text);
      if (value.length === 0) return Promise.resolve(false);
      try {
        host.notify('editor/insertText', { text: value });
        return Promise.resolve(true);
      } catch (error) {
        return Promise.reject(error);
      }
    },
  };

  const workspaceRoot = host.workspaceRoot;
  const workspaceFolders = workspaceRoot
    ? [{ uri: Uri.file(workspaceRoot), name: path.basename(workspaceRoot), index: 0 }]
    : [];
  const workspaceApi = {
    workspaceFolders,
    rootPath: workspaceRoot || undefined,
    asRelativePath(pathOrUri) {
      const value = pathOrUri && typeof pathOrUri === 'object' && 'fsPath' in pathOrUri
        ? pathOrUri.fsPath
        : String(pathOrUri);
      return workspaceRoot ? path.relative(workspaceRoot, value) : value;
    },
  };

  return {
    version: host.apiVersion || API_VERSION,
    commands: commandApi,
    window: windowApi,
    workspace: workspaceApi,
    editor: editorApi,
    Uri,
    Disposable,
  };
}

module.exports = {
  API_VERSION,
  Memento,
  createVscodeApi,
  installVscodeResolver,
};

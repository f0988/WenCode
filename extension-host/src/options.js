'use strict';

const { Uri, toFsPath, isAbsoluteFsPath } = require('./uri');

/**
 * VS Code WebviewOptions → Rust `WebviewOptions` 字段映射与校验。
 *
 * Rust 侧期望 camelCase 字段：
 * enableScripts / enableForms / enableCommandUris / retainContextWhenHidden /
 * localResourceRoots(字符串绝对路径) / portMapping / csp / allowNetwork /
 * devtools / zoom / background / transparent。
 */

const WEBVIEW_OPTION_KEYS = [
  'enableScripts',
  'enableForms',
  'enableCommandUris',
  'localResourceRoots',
  'portMapping',
  'csp',
  'allowNetwork',
  'devtools',
  'zoom',
  'transparent',
  'background',
];

function normalizePortMapping(portMapping) {
  if (portMapping === undefined || portMapping === null) return [];
  if (!Array.isArray(portMapping)) throw new TypeError('portMapping 必须是数组');
  return portMapping.map((entry) => {
    if (!entry || typeof entry !== 'object') throw new TypeError('portMapping 项必须是对象');
    const extensionHostPort = Number(entry.extensionHostPort);
    const webviewPort = Number(entry.webviewPort);
    if (
      !Number.isInteger(extensionHostPort) ||
      extensionHostPort < 0 ||
      extensionHostPort > 65535 ||
      !Number.isInteger(webviewPort) ||
      webviewPort < 0 ||
      webviewPort > 65535
    ) {
      throw new RangeError('portMapping 端口必须是 0..65535 的整数');
    }
    return { extensionHostPort, webviewPort };
  });
}

function normalizeRoots(localResourceRoots, extensionPath) {
  const source =
    localResourceRoots === undefined || localResourceRoots === null
      ? extensionPath
        ? [extensionPath]
        : []
      : localResourceRoots;
  if (!Array.isArray(source)) throw new TypeError('localResourceRoots 必须是 Uri 数组');
  return source.map((root) => {
    const fsPath = toFsPath(root);
    if (!isAbsoluteFsPath(fsPath)) {
      throw new Error(`localResourceRoots 必须是绝对路径：${fsPath}`);
    }
    return fsPath;
  });
}

function normalizeBackground(background) {
  if (background === undefined || background === null) return undefined;
  if (typeof background !== 'object') throw new TypeError('background 必须是 {r,g,b,a} 对象');
  const channel = (value, name) => {
    const n = Number(value);
    if (!Number.isInteger(n) || n < 0 || n > 255) {
      throw new RangeError(`background.${name} 必须是 0..255 的整数`);
    }
    return n;
  };
  return {
    r: channel(background.r, 'r'),
    g: channel(background.g, 'g'),
    b: channel(background.b, 'b'),
    a: background.a === undefined ? 255 : channel(background.a, 'a'),
  };
}

function extractWebviewOptions(raw, { extensionPath } = {}) {
  const input = raw && typeof raw === 'object' ? raw : {};
  const out = {
    enableScripts: Boolean(input.enableScripts),
    enableForms: Boolean(input.enableForms),
    enableCommandUris:
      Array.isArray(input.enableCommandUris)
        ? input.enableCommandUris.filter((item) => typeof item === 'string')
        : Boolean(input.enableCommandUris),
    localResourceRoots: normalizeRoots(input.localResourceRoots, extensionPath),
    portMapping: normalizePortMapping(input.portMapping),
    allowNetwork: input.allowNetwork === undefined ? true : Boolean(input.allowNetwork),
    devtools: Boolean(input.devtools),
    zoom: typeof input.zoom === 'number' && Number.isFinite(input.zoom) ? input.zoom : 1,
    transparent: Boolean(input.transparent),
  };
  if (typeof input.csp === 'string') out.csp = input.csp;
  const background = normalizeBackground(input.background);
  if (background) out.background = background;
  return out;
}

function extractPanelOptions(raw) {
  const input = raw && typeof raw === 'object' ? raw : {};
  return {
    enableFindWidget: Boolean(input.enableFindWidget),
    retainContextWhenHidden: Boolean(input.retainContextWhenHidden),
  };
}

/** 构建发送给宿主的 Rust `WebviewOptions` 对象。 */
function toRustOptions(webviewOptions, panelOptions) {
  const options = {
    enableScripts: Boolean(webviewOptions.enableScripts),
    enableForms: Boolean(webviewOptions.enableForms),
    enableCommandUris: Array.isArray(webviewOptions.enableCommandUris)
      ? webviewOptions.enableCommandUris.length > 0
      : Boolean(webviewOptions.enableCommandUris),
    retainContextWhenHidden: Boolean(panelOptions.retainContextWhenHidden),
    localResourceRoots: Array.from(webviewOptions.localResourceRoots ?? []),
    portMapping: (webviewOptions.portMapping ?? []).map((entry) => ({
      extensionHostPort: entry.extensionHostPort,
      webviewPort: entry.webviewPort,
    })),
    csp: typeof webviewOptions.csp === 'string' ? webviewOptions.csp : null,
    allowNetwork: webviewOptions.allowNetwork !== false,
    devtools: Boolean(webviewOptions.devtools),
    zoom: typeof webviewOptions.zoom === 'number' ? webviewOptions.zoom : 1,
    transparent: Boolean(webviewOptions.transparent),
  };
  if (webviewOptions.background) {
    options.background = {
      r: webviewOptions.background.r,
      g: webviewOptions.background.g,
      b: webviewOptions.background.b,
      a: webviewOptions.background.a,
    };
  }
  return options;
}

/** 返回扩展可见的 `webview.options`（VS Code 形态，localResourceRoots 为 Uri[]）。 */
function publicWebviewOptions(webviewOptions) {
  const out = {
    enableScripts: Boolean(webviewOptions.enableScripts),
    enableForms: Boolean(webviewOptions.enableForms),
    enableCommandUris: webviewOptions.enableCommandUris,
    localResourceRoots: (webviewOptions.localResourceRoots ?? []).map((root) => Uri.file(root)),
    portMapping: (webviewOptions.portMapping ?? []).map((entry) => ({ ...entry })),
  };
  if (webviewOptions.csp !== undefined) out.csp = webviewOptions.csp;
  out.allowNetwork = webviewOptions.allowNetwork !== false;
  out.devtools = Boolean(webviewOptions.devtools);
  out.zoom = typeof webviewOptions.zoom === 'number' ? webviewOptions.zoom : 1;
  out.transparent = Boolean(webviewOptions.transparent);
  if (webviewOptions.background) out.background = { ...webviewOptions.background };
  return out;
}

/** 面板创建参数中同时包含面板选项与 Webview 选项。 */
function extractCreationOptions(raw, { extensionPath } = {}) {
  return {
    webview: extractWebviewOptions(raw, { extensionPath }),
    panel: extractPanelOptions(raw),
  };
}

module.exports = {
  WEBVIEW_OPTION_KEYS,
  extractWebviewOptions,
  extractPanelOptions,
  extractCreationOptions,
  toRustOptions,
  publicWebviewOptions,
  normalizeRoots,
  normalizePortMapping,
};

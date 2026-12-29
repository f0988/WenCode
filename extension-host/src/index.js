'use strict';

/**
 * WenCode Webview —— VS Code Extension Host 兼容层（Node.js）。
 *
 * 典型用法：
 *
 *   const {
 *     WebviewHostClient,
 *     WebviewApi,
 *     Uri,
 *   } = require('@wencode/extension-host-webview');
 *
 *   const host = WebviewHostClient.spawn({
 *     hostPath: 'path/to/webview-host',
 *     backend: 'auto',
 *     extensionId: 'publisher.extension',
 *     extensionPath: __dirname,
 *   });
 *   await host.capabilities(); // 同步 config.scheme 等能力信息
 *   const api = new WebviewApi(host, {
 *     extensionId: 'publisher.extension',
 *     extensionPath: __dirname,
 *   });
 *   const panel = api.window.createWebviewPanel(
 *     'catCoding',
 *     'Cat Coding',
 *     1,
 *     { enableScripts: true, localResourceRoots: [Uri.file(__dirname)] },
 *   );
 *   panel.webview.html = '<!doctype html><h1>hi</h1>';
 *   panel.webview.onDidReceiveMessage((message) => console.log(message));
 */

const { FrameDecoder, FrameError, encodeFrame, parseContentLength } = require('./frame');
const { RpcConnection, RpcError, ConnectionClosedError, RPC_CODES } = require('./rpc');
const { Disposable, createEvent } = require('./event');
const { WebviewHostClient } = require('./host-client');
const {
  Uri,
  toFsPath,
  isAbsoluteFsPath,
  encodeUriPath,
  webviewUri,
} = require('./uri');
const {
  extractWebviewOptions,
  extractPanelOptions,
  extractCreationOptions,
  toRustOptions,
  publicWebviewOptions,
} = require('./options');
const { Webview } = require('./webview');
const { WebviewPanel, parseShowOptions, serializeIconPath } = require('./panel');
const { WebviewView, createCancellationToken } = require('./view');
const { WebviewApi, generateWebviewId, validateWebviewId } = require('./api');
const { ExtensionHost, buildExtensionRoots, parseCli, runCli, PROTOCOL_VERSION, readManifest } = require('./extension-host');
const { GalleryClient, GalleryError } = require('./gallery');
const { installVsix, uninstallExtension, InstallError, defaultInstallDir } = require('./installer');
const { extractZip, ZipError } = require('./zip');

module.exports = {
  // 传输层
  FrameDecoder,
  FrameError,
  encodeFrame,
  parseContentLength,
  RpcConnection,
  RpcError,
  ConnectionClosedError,
  RPC_CODES,
  // 宿主客户端
  WebviewHostClient,
  // VS Code Webview API
  WebviewApi,
  // 编译型扩展宿主
  ExtensionHost,
  buildExtensionRoots,
  parseCli,
  runCli,
  PROTOCOL_VERSION,
  readManifest,
  GalleryClient,
  GalleryError,
  installVsix,
  uninstallExtension,
  InstallError,
  defaultInstallDir,
  extractZip,
  ZipError,
  Webview,
  WebviewPanel,
  WebviewView,
  Uri,
  Disposable,
  createEvent,
  createCancellationToken,
  // 选项与工具
  extractWebviewOptions,
  extractPanelOptions,
  extractCreationOptions,
  toRustOptions,
  publicWebviewOptions,
  toFsPath,
  isAbsoluteFsPath,
  encodeUriPath,
  webviewUri,
  generateWebviewId,
  validateWebviewId,
  parseShowOptions,
  serializeIconPath,
};

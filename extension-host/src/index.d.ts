/**
 * @wencode/extension-host-webview 类型声明。
 *
 * 类型描述的是本包的运行时接口；并未重新导出完整 VS Code API 类型，
 * 以便原生 Extension Host 在未安装 `@types/vscode` 时也能使用。
 */

import type { Buffer } from 'node:buffer';
import type { Readable, Writable } from 'node:stream';

// ---------------------------------------------------------------------------
// 事件与 Disposable
// ---------------------------------------------------------------------------

export class Disposable {
  constructor(callOnDispose: () => void);
  readonly disposed: boolean;
  dispose(): void;
  static from(...disposables: Array<{ dispose(): unknown }>): Disposable;
}

export interface Event<T> {
  (listener: (e: T) => any, thisArgs?: any, disposables?: Disposable[]): Disposable;
  fire(data: T): void;
  readonly size: number;
}

export function createEvent<T>(): Event<T>;

// ---------------------------------------------------------------------------
// 分帧
// ---------------------------------------------------------------------------

export const MAX_FRAME_BYTES: number;
export const MAX_HEADER_BYTES: number;

export class FrameError extends Error {}

export function encodeFrame(payload: string | Buffer): Buffer;
export function parseContentLength(header: string): number;

export interface FrameDecoderOptions {
  maxFrameBytes?: number;
  maxHeaderBytes?: number;
}

export class FrameDecoder {
  constructor(options?: FrameDecoderOptions);
  push(chunk: string | Buffer | Uint8Array): string[];
  finish(): void;
  reset(): void;
  readonly buffered: number;
}

// ---------------------------------------------------------------------------
// JSON-RPC 传输
// ---------------------------------------------------------------------------

export const RPC_CODES: {
  readonly PARSE_ERROR: number;
  readonly INVALID_REQUEST: number;
  readonly METHOD_NOT_FOUND: number;
  readonly INVALID_PARAMS: number;
  readonly INTERNAL_ERROR: number;
  readonly TIMEOUT: number;
};

export interface RpcErrorPayload {
  code: number;
  message: string;
  data?: unknown;
}

export class RpcError extends Error {
  constructor(error: RpcErrorPayload | unknown, fallbackMessage?: string);
  readonly code: number | undefined;
  readonly data?: unknown;
  toJSON(): { code: number | undefined; message: string; data: unknown };
}

export class ConnectionClosedError extends Error {}

export interface RpcNotification {
  method: string;
  params?: any;
}

export type RpcRequestHandler = (method: string, params: any) => any | Promise<any>;
export type RpcCloseListener = (error: Error | null) => void;

export interface RpcConnectionOptions {
  maxFrameBytes?: number;
  defaultTimeoutMs?: number;
}

export class RpcConnection {
  constructor(input: Readable, output: Writable, options?: RpcConnectionOptions);
  request<T = any>(method: string, params?: any, options?: { timeoutMs?: number }): Promise<T>;
  notify(method: string, params?: any): void;
  onNotification(listener: (message: RpcNotification) => void): Disposable;
  onRequest(handler: RpcRequestHandler): Disposable;
  onClose(listener: RpcCloseListener): Disposable;
  close(error?: Error): void;
  dispose(): void;
  readonly closed: boolean;
  readonly pendingCount: number;
}

// ---------------------------------------------------------------------------
// URI
// ---------------------------------------------------------------------------

export interface UriComponents {
  scheme: string;
  authority?: string;
  path?: string;
  query?: string;
  fragment?: string;
}

export interface UriJson {
  scheme: string;
  authority: string;
  path: string;
  query: string;
  fragment: string;
  fsPath: string;
  external: string;
}

export class Uri {
  constructor(
    scheme: string,
    authority?: string,
    path?: string,
    query?: string,
    fragment?: string,
    fsPath?: string,
  );
  readonly scheme: string;
  readonly authority: string;
  readonly path: string;
  readonly query: string;
  readonly fragment: string;
  readonly fsPath: string;
  with(change: {
    scheme?: string;
    authority?: string;
    path?: string;
    query?: string | null;
    fragment?: string | null;
  }): Uri;
  toString(): string;
  toJSON(): UriJson;
  static file(fsPath: string): Uri;
  static parse(value: string): Uri;
}

export function toFsPath(value: Uri | string): string;
export function isAbsoluteFsPath(fsPath: string): boolean;
export function encodeUriPath(fsPath: string): string;
export function webviewUri(
  localResource: Uri | string,
  options: { scheme: string; webviewId: string },
): Uri;

// ---------------------------------------------------------------------------
// Webview 选项
// ---------------------------------------------------------------------------

export interface PortMapping {
  extensionHostPort: number;
  webviewPort: number;
}

export interface WebviewColor {
  r: number;
  g: number;
  b: number;
  a: number;
}

export interface WebviewOptionsInput {
  enableScripts?: boolean;
  enableForms?: boolean;
  enableCommandUris?: boolean | string[];
  localResourceRoots?: Array<Uri | string>;
  portMapping?: PortMapping[];
  csp?: string;
  allowNetwork?: boolean;
  devtools?: boolean;
  zoom?: number;
  transparent?: boolean;
  background?: { r: number; g: number; b: number; a?: number };
  retainContextWhenHidden?: boolean;
  enableFindWidget?: boolean;
  parent?: unknown;
  bounds?: unknown;
}

export interface NormalizedWebviewOptions {
  enableScripts: boolean;
  enableForms: boolean;
  enableCommandUris: boolean | string[];
  localResourceRoots: string[];
  portMapping: PortMapping[];
  allowNetwork: boolean;
  devtools: boolean;
  zoom: number;
  transparent: boolean;
  csp?: string;
  background?: WebviewColor;
}

export interface NormalizedPanelOptions {
  enableFindWidget: boolean;
  retainContextWhenHidden: boolean;
}

export function extractWebviewOptions(
  raw: unknown,
  options?: { extensionPath?: string },
): NormalizedWebviewOptions;
export function extractPanelOptions(raw: unknown): NormalizedPanelOptions;
export function extractCreationOptions(
  raw: unknown,
  options?: { extensionPath?: string },
): { webview: NormalizedWebviewOptions; panel: NormalizedPanelOptions };
export function toRustOptions(
  webviewOptions: NormalizedWebviewOptions,
  panelOptions: NormalizedPanelOptions,
): Record<string, unknown>;
export function publicWebviewOptions(webviewOptions: NormalizedWebviewOptions): {
  enableScripts: boolean;
  enableForms: boolean;
  enableCommandUris: boolean | string[];
  localResourceRoots: Uri[];
  portMapping: PortMapping[];
  csp?: string;
  allowNetwork: boolean;
  devtools: boolean;
  zoom: number;
  transparent: boolean;
  background?: WebviewColor;
};

// ---------------------------------------------------------------------------
// 宿主客户端
// ---------------------------------------------------------------------------

export type BackendName = 'windows' | 'linux' | 'macos' | 'cef' | 'mock' | 'auto' | (string & {});

export interface WebviewHostClientOptions {
  extensionId?: string;
  scheme?: string;
  child?: unknown;
  tmpDir?: string | null;
  getStderr?: (() => string) | null;
}

export interface WebviewHostSpawnOptions {
  hostPath: string;
  backend?: BackendName;
  args?: string[];
  config?: Record<string, unknown>;
  configPath?: string;
  cwd?: string;
  env?: Record<string, string>;
  extensionId?: string;
  scheme?: string;
  maxFrameBytes?: number;
  defaultTimeoutMs?: number;
  onStderr?: (chunk: string) => void;
}

export interface CreateWebviewParams {
  id?: string;
  label?: string;
  parent?: unknown;
  bounds?: unknown;
  options?: Record<string, unknown>;
  html?: string | { html: string; base?: string | null };
  visible?: boolean;
}

export interface WebviewInfo {
  id?: string;
  label?: string;
  extensionId?: string;
  visible?: boolean;
  [key: string]: unknown;
}

export class WebviewHostClient {
  constructor(connection: RpcConnection, options?: WebviewHostClientOptions);
  readonly extensionId: string;
  readonly scheme: string;
  readonly stderr: string;
  readonly closed: boolean;
  readonly connection: RpcConnection;

  static spawn(options: WebviewHostSpawnOptions): WebviewHostClient;

  request<T = any>(method: string, params?: any, options?: { timeoutMs?: number }): Promise<T>;
  notify(method: string, params?: any): void;
  onNotification(listener: (message: RpcNotification) => void): Disposable;
  onClose(listener: RpcCloseListener): Disposable;

  createWebview(params?: CreateWebviewParams): Promise<{ id?: string }>;
  setHtml(id: string, html: string, base?: string): Promise<unknown>;
  postMessage(id: string, message: unknown): Promise<{ delivered?: boolean } | boolean>;
  show(id: string): Promise<unknown>;
  hide(id: string): Promise<unknown>;
  setBounds(id: string, bounds: unknown): Promise<unknown>;
  setOptions(id: string, options: Record<string, unknown>): Promise<unknown>;
  navigate(id: string, url: string): Promise<unknown>;
  focus(id: string): Promise<unknown>;
  reload(id: string, ignoreCache?: boolean): Promise<unknown>;
  evaluate(id: string, script: string): Promise<unknown>;
  disposeWebview(id: string): Promise<unknown>;
  listWebviews(extensionId?: string | null): Promise<WebviewInfo[]>;
  info(id: string): Promise<{ webview?: WebviewInfo; panel?: Record<string, unknown> }>;
  updatePanel(
    id: string,
    changes: { title?: string; iconPath?: string; active?: boolean },
  ): Promise<Record<string, unknown> | undefined>;
  revealPanel(id: string, preserveFocus?: boolean): Promise<unknown>;
  setViewVisibility(id: string, visible: boolean): Promise<unknown>;
  disposeExtension(): Promise<unknown>;
  capabilities(): Promise<{
    protocol?: string;
    backend?: Record<string, unknown>;
    config?: { scheme?: string; [key: string]: unknown };
    methods?: string[];
    [key: string]: unknown;
  }>;
  shutdown(): Promise<unknown>;
  close(options?: { graceful?: boolean; timeoutMs?: number }): Promise<void>;
  dispose(): Promise<void>;
}

// ---------------------------------------------------------------------------
// VS Code 风格 API
// ---------------------------------------------------------------------------

export type ViewColumn = number;

export interface ShowOptions {
  preserveFocus?: boolean;
  viewColumn?: ViewColumn;
}

export interface WebviewLoadState {
  state: 'loading' | 'loaded' | 'failed' | string;
  url?: string;
  error?: string;
  kind?: string;
}

export interface WebviewLoadStateEvent extends WebviewLoadState {}

export class Webview {
  constructor(options: {
    host: WebviewHostClient;
    id: string;
    scheme?: string;
    extensionPath?: string;
    kind?: string;
    visible?: boolean;
  });
  readonly id: string;
  readonly kind: string;
  readonly disposed: boolean;
  html: string;
  options: WebviewOptionsInput;
  readonly cspSource: string;
  readonly loadState: WebviewLoadState | undefined;
  readonly lastHostEvent: { method: string; params: any } | undefined;
  onDidReceiveMessage: Event<any>;
  /** 非 VS Code 标准：加载状态变化（含加载失败与进程崩溃）。 */
  onDidChangeLoadState: Event<WebviewLoadStateEvent>;
  asWebviewUri(localResource: Uri): Uri;
  postMessage(message: unknown): Promise<boolean>;
  whenReady(): Promise<unknown>;
  whenIdle(): Promise<void>;
}

export interface IconPath {
  light?: Uri;
  dark?: Uri;
}

export interface WebviewPanelOnDidChangeViewStateEvent {
  readonly webviewPanel: WebviewPanel;
  readonly active: boolean;
}

export interface SerializedPanel {
  viewType: string;
  id?: string;
  title?: string;
  state?: any;
  viewColumn?: number;
  visible?: boolean;
  options?: WebviewOptionsInput;
}

export class WebviewPanel {
  readonly webview: Webview;
  readonly viewType: string;
  readonly viewColumn: ViewColumn;
  readonly active: boolean;
  readonly visible: boolean;
  title: string;
  iconPath: Uri | IconPath | string | undefined;
  options: NormalizedPanelOptions;
  /** 非 VS Code 标准：面板状态（配合序列化恢复）。 */
  state: any;
  readonly documentTitle: string | undefined;
  readonly disposed: boolean;
  onDidDispose: Event<void>;
  onDidChangeViewState: Event<WebviewPanelOnDidChangeViewStateEvent>;
  reveal(viewColumn?: ViewColumn, preserveFocus?: boolean): Promise<void>;
  dispose(): Promise<void>;
  serialize(): SerializedPanel;
}

export interface CancellationToken {
  readonly isCancellationRequested: boolean;
  readonly onCancellationRequested: Event<void>;
}

export function createCancellationToken(): CancellationToken & { _cancel(): void };

export interface WebviewViewOnDidChangeVisibilityEvent {}

export class WebviewView {
  readonly webview: Webview;
  readonly viewType: string;
  title: string;
  description: string | undefined;
  readonly visible: boolean;
  /** 非 VS Code 标准：视图状态（配合持久化）。 */
  state: any;
  readonly documentTitle: string | undefined;
  readonly disposed: boolean;
  onDidChangeVisibility: Event<void>;
  onDidDispose: Event<void>;
  show(preserveFocus?: boolean): Promise<void>;
  /** 非 VS Code 标准：关闭该视图并销毁 Webview。 */
  dispose(): Promise<void>;
}

export interface WebviewPanelSerializer<T = any> {
  deserializeWebviewPanel(webviewPanel: WebviewPanel, state: T | undefined): Promise<void> | void;
}

export interface WebviewViewProvider {
  resolveWebviewView(
    webviewView: WebviewView,
    context: { state: any },
    token: CancellationToken,
  ): Promise<void> | void;
}

export interface WebviewViewProviderOptions {
  webviewOptions?: WebviewOptionsInput;
}

export interface ResolveWebviewViewParams {
  id?: string;
  state?: any;
  visible?: boolean;
  bounds?: unknown;
  options?: WebviewOptionsInput;
  title?: string;
}

export interface WebviewApiWindow {
  createWebviewPanel(
    viewType: string,
    title: string,
    showOptions?: ViewColumn | ShowOptions,
    options?: WebviewOptionsInput,
  ): WebviewPanel;
  registerWebviewPanelSerializer<T = any>(
    viewType: string,
    serializer: WebviewPanelSerializer<T>,
  ): Disposable;
  registerWebviewViewProvider(
    viewType: string,
    provider: WebviewViewProvider,
    options?: WebviewViewProviderOptions,
  ): Disposable;
  createWebviewView(viewType: string, params?: ResolveWebviewViewParams): Promise<WebviewView>;
  restoreWebviewPanel(data: SerializedPanel): Promise<WebviewPanel>;
  restoreWebviewPanels(serializedPanels: SerializedPanel[]): Promise<WebviewPanel[]>;
}

export class WebviewApi {
  constructor(
    host: WebviewHostClient,
    options?: { extensionId?: string; extensionPath?: string; scheme?: string },
  );
  readonly extensionId: string;
  readonly extensionPath: string | undefined;
  readonly scheme: string;
  readonly disposed: boolean;
  readonly panels: WebviewPanel[];
  readonly views: WebviewView[];
  readonly window: WebviewApiWindow;

  createWebviewPanel(
    viewType: string,
    title: string,
    showOptions?: ViewColumn | ShowOptions,
    options?: WebviewOptionsInput,
  ): WebviewPanel;
  registerWebviewPanelSerializer<T = any>(
    viewType: string,
    serializer: WebviewPanelSerializer<T>,
  ): Disposable;
  registerWebviewViewProvider(
    viewType: string,
    provider: WebviewViewProvider,
    options?: WebviewViewProviderOptions,
  ): Disposable;
  resolveWebviewView(viewType: string, params?: ResolveWebviewViewParams): Promise<WebviewView>;
  restoreWebviewPanel(data: SerializedPanel): Promise<WebviewPanel>;
  restoreWebviewPanels(serializedPanels: SerializedPanel[]): Promise<WebviewPanel[]>;
  dispose(): Promise<void>;
}

// ---------------------------------------------------------------------------
// 工具函数
// ---------------------------------------------------------------------------

export function generateWebviewId(): string;
export function validateWebviewId(id: string): void;
export function parseShowOptions(
  showOptions?: ViewColumn | ShowOptions,
): { viewColumn: ViewColumn; preserveFocus: boolean };
export function serializeIconPath(iconPath: Uri | IconPath | string | undefined): string | null;

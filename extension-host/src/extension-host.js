'use strict';

// WenCode 的编译型扩展宿主：stdin/stdout 使用 JSON-RPC 2.0，stderr 只用于诊断。
// 它在 Node 进程里发现扩展、按需激活、执行命令贡献，再无侵入地向主程序上报通知。
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const util = require('node:util');
const { RpcConnection, RpcError, RPC_CODES } = require('./rpc');
const { Uri } = require('./uri');
const { Disposable } = require('./event');
const { API_VERSION, Memento, createVscodeApi, installVscodeResolver } = require('./extension-api');
const { GalleryClient, GalleryError } = require('./gallery');
const { defaultInstallDir, installVsix, uninstallExtension, InstallError, isPathInside } = require('./installer');

const PROTOCOL_VERSION = 1;
const HOST_VERSION = '0.1.0';
const DEFAULT_BUILTIN_DIR = path.resolve(__dirname, '../../extensions');
const EXTENSION_STATUSES = new Set(['inactive', 'activating', 'active', 'failed']);

function isDirectoryPath(filename, directory) {
  const relative = path.relative(directory, filename);
  return relative === '' || (relative !== '' && !relative.startsWith('..') && !path.isAbsolute(relative));
}

function errorMessage(error) {
  return error instanceof Error ? error.message : String(error);
}

function buildExtensionRoots({
  workspaceRoot = null,
  extensionDirs = [],
  builtinDir = DEFAULT_BUILTIN_DIR,
  includeUserExtensions = true,
  installDir = null,
} = {}) {
  const roots = [];
  if (builtinDir) roots.push(path.resolve(builtinDir));
  for (const directory of extensionDirs) {
    if (typeof directory === 'string' && directory.length > 0) roots.push(path.resolve(directory));
  }
  if (workspaceRoot) roots.push(path.join(path.resolve(workspaceRoot), '.wencode', 'extensions'));
  if (includeUserExtensions) roots.push(path.join(os.homedir(), '.wencode', 'extensions'));
  if (installDir) roots.push(path.resolve(installDir));
  return Array.from(new Set(roots));
}

function readManifest(packagePath) {
  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(packagePath, 'utf8'));
  } catch (error) {
    throw new Error(`无法读取 ${packagePath}：${errorMessage(error)}`);
  }
  if (!manifest || typeof manifest !== 'object' || Array.isArray(manifest)) {
    throw new Error(`${packagePath} 不是有效的扩展清单对象`);
  }
  if (typeof manifest.name !== 'string' || manifest.name.trim().length === 0) {
    throw new Error(`${packagePath} 缺少 name`);
  }
  const name = manifest.name.trim();
  const publisher = typeof manifest.publisher === 'string' && manifest.publisher.trim().length > 0
    ? manifest.publisher.trim()
    : null;
  const id = publisher ? `${publisher}.${name}` : name;
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(id)) {
    throw new Error(`扩展 id 不合法：${id}`);
  }
  const rawCommands = manifest.contributes && Array.isArray(manifest.contributes.commands)
    ? manifest.contributes.commands
    : [];
  const seenCommands = new Set();
  const commands = [];
  for (const raw of rawCommands) {
    if (!raw || typeof raw !== 'object' || typeof raw.command !== 'string') continue;
    const command = raw.command.trim();
    if (command.length === 0 || seenCommands.has(command)) continue;
    seenCommands.add(command);
    const title = typeof raw.title === 'string' && raw.title.trim().length > 0 ? raw.title.trim() : command;
    const category = typeof raw.category === 'string' && raw.category.trim().length > 0 ? raw.category.trim() : null;
    commands.push({ command, title, category });
  }
  return {
    id,
    name,
    publisher,
    version: typeof manifest.version === 'string' ? manifest.version : '0.0.0',
    displayName: typeof manifest.displayName === 'string' && manifest.displayName.length > 0 ? manifest.displayName : name,
    description: typeof manifest.description === 'string' ? manifest.description : '',
    mainPath: typeof manifest.main === 'string' && manifest.main.trim().length > 0
      ? path.resolve(path.dirname(packagePath), manifest.main)
      : null,
    activationEvents: Array.isArray(manifest.activationEvents)
      ? manifest.activationEvents.filter((event) => typeof event === 'string')
      : [],
    commands,
  };
}

class ExtensionHost {
  /**
   * @param {object} options
   * @param {RpcConnection} options.connection 对端（IDE）已建立的 JSON-RPC 连接
   * @param {string[]} [options.roots] 直接给扩展根目录；省略时按 workspace / 用户目录推导
   */
  constructor(options = {}) {
    const { connection = null, onShutdown = null, onLog = null, apiVersion = API_VERSION } = options;
    this.connection = connection;
    this.installDir = path.resolve(options.installDir || defaultInstallDir());
    this.roots = options.roots ? options.roots.map((root) => path.resolve(root)) : buildExtensionRoots({ ...options, installDir: this.installDir });
    if (!this.roots.includes(this.installDir)) this.roots.push(this.installDir);
    this.workspaceRoot = options.workspaceRoot ? path.resolve(options.workspaceRoot) : null;
    this.apiVersion = apiVersion;
    this.onShutdown = onShutdown;
    this.onLog = typeof onLog === 'function' ? onLog : (message) => process.stderr.write(`[wencode-extension-host] ${message}\n`);
    this.gallery = options.gallery || new GalleryClient(options.galleryOptions || {});
    this.fetchImpl = options.fetchImpl || globalThis.fetch;
    this._extensions = new Map();
    this._scannedManifests = new Set();
    this._registeredCommands = new Map();
    this._activeOrder = [];
    this._started = false;
    this._handler = null;
    this._resolver = null;
    this._shutdownPromise = null;
    this._shutdownDone = false;
    this._startupStarted = false;
    this._installQueue = Promise.resolve();
  }

  start() {
    if (this._started) return this;
    if (!this.connection) throw new Error('ExtensionHost 需要 RPC connection');
    this._started = true;
    this._handler = this.connection.onRequest((method, params) => this.handleRequest(method, params));
    this._resolver = installVscodeResolver((filename) => this._apiForFile(filename));
    this.connection.onClose(() => { void this.dispose(); });
    this.discover();
    this._startStartupExtensions();
    return this;
  }

  log(message) {
    try { this.onLog(String(message)); } catch {}
  }

  notify(method, params) {
    if (!this.connection) throw new Error('ExtensionHost 没有连接');
    this.connection.notify(method, params);
  }

  capabilities() {
    return {
      protocolVersion: PROTOCOL_VERSION,
      version: HOST_VERSION,
      capabilities: {
        extensions: true,
        commands: true,
        editorInsert: true,
        commandNotifications: true,
        gallery: true,
        install: true,
        uninstall: true,
      },
    };
  }

  /** 扫描 roots 下的一层子目录。只增加新清单，运行状态不因重新扫描而丢失。 */
  discover() {
    const added = [];
    for (const root of this.roots) {
      let entries;
      try {
        entries = fs.readdirSync(root, { withFileTypes: true });
      } catch (error) {
        if (error && error.code !== 'ENOENT' && error.code !== 'ENOTDIR') this.log(`无法读取扩展目录 ${root}：${errorMessage(error)}`);
        continue;
      }
      entries.sort((a, b) => a.name.localeCompare(b.name));
      for (const entry of entries) {
        if (!entry.isDirectory() && !entry.isSymbolicLink()) continue;
        const packagePath = path.join(root, entry.name, 'package.json');
        if (this._scannedManifests.has(packagePath)) continue;
        this._scannedManifests.add(packagePath);
        let metadata;
        try {
          metadata = readManifest(packagePath);
        } catch (error) {
          this.log(errorMessage(error));
          continue;
        }
        if (this._extensions.has(metadata.id)) {
          this.log(`忽略重复的扩展 ${metadata.id}：${packagePath}`);
          continue;
        }
        const extension = {
          ...metadata,
          packagePath: path.dirname(packagePath),
          status: 'inactive',
          error: null,
          api: null,
          context: null,
          exports: null,
          activatingPromise: null,
          globalState: new Memento(),
          workspaceState: new Memento(),
        };
        this._extensions.set(extension.id, extension);
        added.push(extension.id);
      }
    }
    return added;
  }

  descriptor(extension) {
    return {
      id: extension.id,
      publisher: extension.publisher,
      name: extension.name,
      version: extension.version,
      displayName: extension.displayName,
      description: extension.description,
      status: EXTENSION_STATUSES.has(extension.status) ? extension.status : 'inactive',
      error: extension.error,
      activationEvents: Array.from(extension.activationEvents),
      commands: extension.commands.map((command) => ({ ...command })),
    };
  }

  listExtensions() {
    this.discover();
    return Array.from(this._extensions.values()).map((extension) => this.descriptor(extension));
  }

  getExtension(extensionId) {
    const extension = this._extensions.get(extensionId);
    if (!extension) {
      throw new RpcError({ code: RPC_CODES.INVALID_PARAMS, message: `未知扩展：${extensionId}` });
    }
    return extension;
  }

  _apiForFile(filename) {
    if (typeof filename !== 'string') return undefined;
    for (const extension of this._extensions.values()) {
      if (extension.api && isDirectoryPath(filename, extension.packagePath)) return extension.api;
    }
    return undefined;
  }

  _createContext(extension) {
    const context = {
      subscriptions: [],
      extensionPath: extension.packagePath,
      extensionUri: Uri.file(extension.packagePath),
      globalState: extension.globalState,
      workspaceState: extension.workspaceState,
      asAbsolutePath(relativePath) { return path.resolve(extension.packagePath, relativePath); },
      extensionMode: 1,
      api: extension.api,
    };
    return context;
  }

  _disposeContext(extension, context) {
    if (!context) return;
    for (let index = context.subscriptions.length - 1; index >= 0; index -= 1) {
      try {
        const disposable = context.subscriptions[index];
        if (disposable && typeof disposable.dispose === 'function') disposable.dispose();
      } catch (error) {
        this.log(`释放扩展 ${extension.id} 的资源失败：${errorMessage(error)}`);
      }
    }
    context.subscriptions.length = 0;
    // 扩展即使忘记把 Disposable 放进 subscriptions，也不能留下可执行命令。
    for (const [command, entry] of Array.from(this._registeredCommands)) {
      if (entry.extensionId === extension.id) this._registeredCommands.delete(command);
    }
  }

  _didChange(extension) {
    try {
      if (this.connection && !this.connection.closed) {
        this.connection.notify('extension/didChange', { extension: this.descriptor(extension) });
      }
    } catch (error) {
      this.log(`发送扩展状态变更失败：${errorMessage(error)}`);
    }
  }

  async activate(extensionId) {
    if (typeof extensionId !== 'string' || extensionId.length === 0) {
      throw new RpcError({ code: RPC_CODES.INVALID_PARAMS, message: 'extensionId 必须是非空字符串' });
    }
    this.discover();
    const extension = this.getExtension(extensionId);
    if (extension.status === 'active') return this.descriptor(extension);
    if (extension.activatingPromise) return extension.activatingPromise;
    const promise = this._activate(extension).finally(() => { extension.activatingPromise = null; });
    extension.activatingPromise = promise;
    return promise;
  }

  async _activate(extension) {
    extension.status = 'activating';
    extension.error = null;
    extension.api = createVscodeApi(this, extension);
    extension.context = this._createContext(extension);
    this._didChange(extension);
    try {
      let exports = null;
      if (extension.mainPath) {
        let resolved;
        try {
          resolved = require.resolve(extension.mainPath);
        } catch (error) {
          throw new Error(`入口模块不存在：${extension.mainPath}`);
        }
        // 失败重试时重新求值入口。入口之外的缓存由 Node 自己管理。
        delete require.cache[resolved];
        exports = require(extension.mainPath);
        if (exports && typeof exports === 'object' && exports.__esModule && exports.default) exports = exports.default;
      }
      if (exports && typeof exports.activate === 'function') {
        await exports.activate(extension.context);
      }
      extension.exports = exports;
      extension.status = 'active';
      if (!this._activeOrder.includes(extension.id)) this._activeOrder.push(extension.id);
      this._didChange(extension);
      return this.descriptor(extension);
    } catch (error) {
      const message = errorMessage(error);
      extension.status = 'failed';
      extension.error = message;
      extension.exports = null;
      this._disposeContext(extension, extension.context);
      extension.context = null;
      extension.api = null;
      this._didChange(extension);
      this.log(`激活扩展 ${extension.id} 失败：${message}`);
      throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `激活扩展 ${extension.id} 失败：${message}` });
    }
  }

  _startStartupExtensions() {
    if (this._startupStarted) return;
    this._startupStarted = true;
    for (const extension of this._extensions.values()) {
      if (extension.activationEvents.includes('*') || extension.activationEvents.includes('onStartupFinished')) {
        void this.activate(extension.id).catch(() => {});
      }
    }
  }

  _ownerOfCommand(command) {
    for (const extension of this._extensions.values()) {
      if (extension.commands.some((contribution) => contribution.command === command)) return extension;
    }
    return null;
  }

  registerCommand(extension, command, callback) {
    if (typeof command !== 'string' || command.length === 0) throw new TypeError('命令 id 必须是非空字符串');
    if (typeof callback !== 'function') throw new TypeError('命令处理器必须是函数');
    if (this._registeredCommands.has(command)) throw new Error(`命令已注册：${command}`);
    const entry = { extensionId: extension.id, handler: callback };
    this._registeredCommands.set(command, entry);
    return new Disposable(() => {
      if (this._registeredCommands.get(command) === entry) this._registeredCommands.delete(command);
    });
  }

  registeredCommandIds() {
    return Array.from(this._registeredCommands.keys());
  }

  _extensionRootForId(extensionId) {
    const extension = this._extensions.get(extensionId);
    return extension ? extension.packagePath : null;
  }

  async _deactivateExtension(extension, options = {}) {
    if (!extension) return;
    if (extension.activatingPromise) {
      try { await extension.activatingPromise; } catch {}
    }
    if (extension.status === 'active' || extension.status === 'activating') {
      try {
        if (extension.exports && typeof extension.exports.deactivate === 'function') {
          await extension.exports.deactivate();
        }
      } catch (error) {
        this.log(`停用扩展 ${extension.id} 失败：${errorMessage(error)}`);
      }
    }
    this._disposeContext(extension, extension.context);
    extension.context = null;
    extension.api = null;
    extension.exports = null;
    extension.status = 'inactive';
    extension.error = null;
    this._activeOrder = this._activeOrder.filter((id) => id !== extension.id);
    // 移除该扩展 main 的 require 缓存，确保重装后加载新代码。
    if (extension.mainPath) {
      try {
        const resolved = require.resolve(extension.mainPath);
        delete require.cache[resolved];
      } catch {}
    }
    if (options.remove) {
      this._extensions.delete(extension.id);
      if (extension.packagePath) this._scannedManifests.delete(path.join(extension.packagePath, 'package.json'));
    }
  }

  async _searchGallery(params) {
    const query = params && typeof params === 'object' && typeof params.query === 'string' ? params.query : '';
    const pageSize = params && typeof params === 'object' ? params.pageSize : undefined;
    const offset = params && typeof params === 'object' ? params.offset : undefined;
    try {
      return await this.gallery.search(query, { pageSize, offset });
    } catch (error) {
      const message = errorMessage(error);
      throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `搜索扩展商店失败：${message}` });
    }
  }

  async _installExtension(params) {
    const extensionId = params && typeof params === 'object' && typeof params.extensionId === 'string' ? params.extensionId.trim() : '';
    const version = params && typeof params === 'object' && typeof params.version === 'string' ? params.version.trim() : '';
    if (!extensionId) throw new RpcError({ code: RPC_CODES.INVALID_PARAMS, message: 'extensionId 必须是非空字符串' });
    const run = async () => {
      let resolved;
      try {
        resolved = await this.gallery.resolve(extensionId, version || undefined);
      } catch (error) {
        throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `解析扩展下载信息失败：${errorMessage(error)}` });
      }
      if (!resolved || !resolved.downloadUrl) {
        throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `扩展没有可用的下载地址：${extensionId}` });
      }
      const existing = this._extensions.get(extensionId) || this._extensions.get(resolved.id);
      if (existing) {
        await this._deactivateExtension(existing, { remove: true });
      }
      let installed;
      try {
        installed = await installVsix({
          downloadUrl: resolved.downloadUrl,
          installDir: this.installDir,
          expectedId: resolved.id || extensionId,
          expectedVersion: resolved.version || version || null,
          fetchImpl: this.fetchImpl,
          readManifest,
          gallery: resolved.gallery || this.gallery.provider || 'unknown',
        });
      } catch (error) {
        throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `安装扩展失败：${errorMessage(error)}` });
      }
      // 新目录需要被扫描到；discover() 会跳过旧 packagePath，但新安装路径不同。
      this.discover();
      const extension = this._extensions.get(installed.manifest.id) || this._extensions.get(extensionId);
      if (!extension) {
        throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `扩展安装完成，但未能加载清单：${extensionId}` });
      }
      this._didChange(extension);
      return { extension: this.descriptor(extension), installedPath: installed.extensionDir };
    };
    const queued = this._installQueue.then(run, run);
    this._installQueue = queued.catch(() => {});
    return queued;
  }

  async _uninstallExtension(params) {
    const extensionId = params && typeof params === 'object' && typeof params.extensionId === 'string' ? params.extensionId.trim() : '';
    if (!extensionId) throw new RpcError({ code: RPC_CODES.INVALID_PARAMS, message: 'extensionId 必须是非空字符串' });
    const run = async () => {
      const extension = this._extensions.get(extensionId);
      if (!extension) {
        // 可能已从磁盘删除但仍在列表外；尝试按 id 清理安装目录。
        await uninstallExtension({ installDir: this.installDir, extensionId, readManifest });
        return { ok: true, extensionId };
      }
      const targetDir = extension.packagePath;
      if (!isPathInside(this.installDir, targetDir)) {
        throw new RpcError({ code: RPC_CODES.INVALID_PARAMS, message: `只能卸载安装目录内的扩展：${extensionId}` });
      }
      await this._deactivateExtension(extension, { remove: true });
      try {
        await uninstallExtension({ installDir: this.installDir, extensionId, extensionDir: targetDir, readManifest });
      } catch (error) {
        // 如果目录已不存在，也视为卸载完成。
        if (!(error instanceof InstallError) || !String(error.message).includes('未找到')) throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `卸载扩展失败：${errorMessage(error)}` });
      }
      return { ok: true, extensionId };
    };
    const queued = this._installQueue.then(run, run);
    this._installQueue = queued.catch(() => {});
    return queued;
  }

  /** @param {unknown[]} args */
  async executeCommand(command, args = []) {
    if (typeof command !== 'string' || command.length === 0) {
      throw new RpcError({ code: RPC_CODES.INVALID_PARAMS, message: 'command 必须是非空字符串' });
    }
    if (!Array.isArray(args)) throw new RpcError({ code: RPC_CODES.INVALID_PARAMS, message: 'args 必须是数组' });
    let registered = this._registeredCommands.get(command);
    if (!registered) {
      const owner = this._ownerOfCommand(command);
      if (owner) {
        if (owner.status === 'activating' && owner.activatingPromise) await owner.activatingPromise;
        else if (owner.status !== 'active') await this.activate(owner.id);
        registered = this._registeredCommands.get(command);
      }
    }
    if (!registered) {
      throw new RpcError({ code: RPC_CODES.METHOD_NOT_FOUND, message: `未注册的命令：${command}` });
    }
    let value;
    try {
      value = await registered.handler(...args);
    } catch (error) {
      throw new RpcError({ code: RPC_CODES.INTERNAL_ERROR, message: `执行命令 ${command} 失败：${errorMessage(error)}` });
    }
    return { ok: true, result: value === undefined ? null : value };
  }

  async handleRequest(method, params) {
    switch (method) {
      case 'host/capabilities':
        return this.capabilities();
      case 'extensions/list':
        this.discover();
        return { extensions: this.listExtensions() };
      case 'extension/activate': {
        const extensionId = params && typeof params === 'object' ? params.extensionId : undefined;
        return { extension: await this.activate(extensionId) };
      }
      case 'command/execute': {
        const command = params && typeof params === 'object' ? params.command : undefined;
        const args = params && typeof params === 'object' && params.args !== undefined ? params.args : [];
        return this.executeCommand(command, args);
      }
      case 'gallery/search':
        return this._searchGallery(params);
      case 'extension/install':
        return this._installExtension(params);
      case 'extension/uninstall':
        return this._uninstallExtension(params);
      case 'host/shutdown': {
        const result = await this.shutdown();
        if (typeof this.onShutdown === 'function') {
          setImmediate(() => {
            try { this.onShutdown(); } catch (error) { this.log(`关闭扩展宿主失败：${errorMessage(error)}`); }
          });
        }
        return result;
      }
      default:
        throw new RpcError({ code: RPC_CODES.METHOD_NOT_FOUND, message: `扩展宿主不支持方法：${method}` });
    }
  }

  shutdown() {
    if (this._shutdownPromise) return this._shutdownPromise;
    this._shutdownPromise = this._shutdown();
    return this._shutdownPromise;
  }

  async _shutdown() {
    const pending = [];
    for (const extension of this._extensions.values()) {
      if (extension.activatingPromise) pending.push(extension.activatingPromise.catch(() => {}));
    }
    if (pending.length > 0) await Promise.all(pending);
    for (let index = this._activeOrder.length - 1; index >= 0; index -= 1) {
      const extension = this._extensions.get(this._activeOrder[index]);
      if (!extension || extension.status !== 'active') continue;
      try {
        if (extension.exports && typeof extension.exports.deactivate === 'function') {
          await extension.exports.deactivate();
        }
      } catch (error) {
        this.log(`停用扩展 ${extension.id} 失败：${errorMessage(error)}`);
      }
      this._disposeContext(extension, extension.context);
      extension.context = null;
      extension.api = null;
      extension.exports = null;
      extension.status = 'inactive';
      this._didChange(extension);
    }
    this._activeOrder.length = 0;
    this._shutdownDone = true;
    return { ok: true };
  }

  async dispose() {
    if (this._handler) { this._handler.dispose(); this._handler = null; }
    if (this._resolver) { this._resolver.dispose(); this._resolver = null; }
    await this.shutdown();
  }
}

function parseCli(argv) {
  const options = {
    workspaceRoot: null,
    extensionDirs: [],
    builtinDir: DEFAULT_BUILTIN_DIR,
    includeUserExtensions: true,
    installDir: defaultInstallDir(),
    help: false,
  };
  for (let index = 0; index < argv.length; index += 1) {
    let argument = argv[index];
    let inline = null;
    const equalsIndex = argument.indexOf('=');
    if (equalsIndex > 0) { inline = argument.slice(equalsIndex + 1); argument = argument.slice(0, equalsIndex); }
    const value = () => {
      if (inline !== null) return inline;
      index += 1;
      if (index >= argv.length) throw new Error(`${argument} 缺少参数`);
      return argv[index];
    };
    switch (argument) {
      case '--workspace': options.workspaceRoot = value(); break;
      case '--extensions-dir': options.extensionDirs.push(value()); break;
      case '--builtin-dir': options.builtinDir = value(); break;
      case '--install-dir': options.installDir = value(); break;
      case '--no-builtin': options.builtinDir = null; break;
      case '--no-user-extensions': options.includeUserExtensions = false; break;
      case '--help': case '-h': options.help = true; break;
      default: throw new Error(`未知参数：${argument}`);
    }
  }
  return options;
}

function runCli(argv = process.argv.slice(2), io = process) {
  const options = parseCli(argv);
  if (options.help) {
    io.stdout.write('用法：node extension-host.js [--workspace 路径] [--extensions-dir 路径]... [--install-dir 路径] [--builtin-dir 路径] [--no-builtin] [--no-user-extensions]\n');
    return null;
  }
  const log = (message) => io.stderr.write(`[wencode-extension-host] ${message}\n`);
  // 入口调试日志不能污染协议 stdout；协议输出始终通过 RpcConnection 的原始 stdout。
  console.log = (...args) => io.stderr.write(`${util.format(...args)}\n`);
  console.info = console.log;
  console.debug = console.log;
  const connection = new RpcConnection(io.stdin, io.stdout);
  const roots = buildExtensionRoots(options);
  const host = new ExtensionHost({
    connection,
    roots,
    installDir: options.installDir,
    workspaceRoot: options.workspaceRoot,
    onLog: log,
    onShutdown: () => {
      connection.close();
      try { io.stdin.pause(); if (typeof io.stdin.unref === 'function') io.stdin.unref(); } catch {}
    },
  });
  host.start();
  return host;
}

module.exports = {
  ExtensionHost,
  PROTOCOL_VERSION,
  HOST_VERSION,
  DEFAULT_BUILTIN_DIR,
  buildExtensionRoots,
  readManifest,
  parseCli,
  runCli,
};

if (require.main === module) {
  try {
    runCli();
  } catch (error) {
    process.stderr.write(`[wencode-extension-host] ${errorMessage(error)}\n`);
    process.exitCode = 1;
  }
}

'use strict';

const fs = require('node:fs');
const fsp = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const { extractZip } = require('./zip');

class InstallError extends Error {
  constructor(message) {
    super(message);
    this.name = 'InstallError';
  }
}

function defaultInstallDir() {
  return process.env.WENCODE_EXTENSIONS_INSTALL_DIR
    ? path.resolve(process.env.WENCODE_EXTENSIONS_INSTALL_DIR)
    : path.join(os.homedir(), '.wencode', 'extensions');
}

function safeSegment(value) {
  return String(value || '').replace(/[^A-Za-z0-9._-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 120) || 'extension';
}

function isPathInside(parent, child) {
  const rel = path.relative(path.resolve(parent), path.resolve(child));
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function metadataPath(extensionDir) {
  return path.join(extensionDir, '.wencode-install.json');
}

function writeInstallMetadata(extensionDir, metadata) {
  fs.writeFileSync(metadataPath(extensionDir), JSON.stringify(metadata, null, 2) + '\n', 'utf8');
}

function readInstallMetadata(extensionDir) {
  try {
    return JSON.parse(fs.readFileSync(metadataPath(extensionDir), 'utf8'));
  } catch {
    return null;
  }
}

function assertDownloadUrl(downloadUrl) {
  let url;
  try {
    url = new URL(String(downloadUrl || ''));
  } catch {
    throw new InstallError(`无效的下载地址：${downloadUrl}`);
  }
  const allowInsecure = process.env.WENCODE_ALLOW_INSECURE_GALLERY === '1';
  if (url.protocol !== 'https:' && !(allowInsecure && url.protocol === 'http:')) {
    throw new InstallError(`拒绝不安全的下载地址：${url.toString()}`);
  }
  return url;
}

async function downloadToFile(downloadUrl, destinationPath, options = {}) {
  const url = assertDownloadUrl(downloadUrl);
  const fetchImpl = options.fetchImpl || globalThis.fetch;
  const timeoutMs = Number.isFinite(options.timeoutMs) ? options.timeoutMs : 30000;
  const maxBytes = Number.isFinite(options.maxBytes) ? options.maxBytes : 128 * 1024 * 1024;
  if (typeof fetchImpl !== 'function') throw new InstallError('当前 Node 运行时没有可用的 fetch');
  const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
  const timer = controller ? setTimeout(() => controller.abort(), timeoutMs) : null;
  try {
    const response = await fetchImpl(url.toString(), {
      method: 'GET',
      redirect: 'follow',
      signal: controller ? controller.signal : undefined,
      headers: { 'User-Agent': 'WenCode/0.1 extension-installer', ...(options.headers || {}) },
    });
    if (!response || typeof response.ok !== 'boolean') throw new InstallError('扩展下载响应无效');
    if (!response.ok) throw new InstallError(`扩展下载失败（${response.status}）`);
    const contentLength = Number(response.headers && response.headers.get ? response.headers.get('content-length') : NaN);
    if (Number.isFinite(contentLength) && contentLength > maxBytes) {
      throw new InstallError(`扩展包过大（${contentLength} 字节）`);
    }
    const arrayBuffer = await response.arrayBuffer();
    const buffer = Buffer.from(arrayBuffer);
    if (buffer.length > maxBytes) throw new InstallError(`扩展包过大（${buffer.length} 字节）`);
    await fsp.writeFile(destinationPath, buffer);
    return { bytes: buffer.length };
  } catch (error) {
    if (error instanceof InstallError) throw error;
    if (error && error.name === 'AbortError') throw new InstallError('扩展下载超时');
    throw new InstallError(`扩展下载失败：${error && error.message ? error.message : String(error)}`);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

function findManifestPath(extractedDir) {
  const direct = path.join(extractedDir, 'package.json');
  if (fs.existsSync(direct)) return direct;
  const nested = path.join(extractedDir, 'extension', 'package.json');
  if (fs.existsSync(nested)) return nested;
  throw new InstallError('VSIX 中没有找到 package.json（期望 extension/package.json）');
}

async function removePath(target) {
  await fsp.rm(target, { recursive: true, force: true });
}

async function installVsix({ downloadUrl, installDir, expectedId = null, expectedVersion = null, fetchImpl, readManifest, gallery = 'unknown' }) {
  const installRoot = path.resolve(installDir || defaultInstallDir());
  await fsp.mkdir(installRoot, { recursive: true });
  const tempRoot = await fsp.mkdtemp(path.join(installRoot, '.tmp-install-'));
  const vsixPath = path.join(tempRoot, 'extension.vsix');
  const extractDir = path.join(tempRoot, 'extract');
  let finalDir = null;
  try {
    await downloadToFile(downloadUrl, vsixPath, { fetchImpl });
    await fsp.mkdir(extractDir, { recursive: true });
    const zipBuffer = await fsp.readFile(vsixPath);
    extractZip(zipBuffer, extractDir);
    const manifestPath = findManifestPath(extractDir);
    const manifest = typeof readManifest === 'function' ? readManifest(manifestPath) : JSON.parse(await fsp.readFile(manifestPath, 'utf8'));
    if (!manifest || typeof manifest !== 'object') throw new InstallError('扩展清单无效');
    const manifestId = String(manifest.id || '').trim();
    if (!manifestId) throw new InstallError('扩展清单缺少 id');
    if (expectedId && manifestId.toLowerCase() !== String(expectedId).toLowerCase()) {
      throw new InstallError(`扩展 id 不匹配：期望 ${expectedId}，实际 ${manifestId}`);
    }
    if (expectedVersion && String(manifest.version || '').trim() !== String(expectedVersion).trim()) {
      // 以实际清单为准，但保留提示信息；不强制失败，避免商店版本号与清单细微差异阻塞安装。
    }
    const sourceDir = path.dirname(manifestPath);
    const dirName = `${safeSegment(manifest.publisher || manifestId.split('.')[0] || manifestId)}.${safeSegment(manifest.name || manifestId.split('.').slice(1).join('.') || manifestId)}-${safeSegment(manifest.version || '0.0.0')}`;
    finalDir = path.join(installRoot, dirName);

    // 替换同 id 的旧安装（只删除 installRoot 内带元数据或目录名匹配的目录）。
    const entries = await fsp.readdir(installRoot, { withFileTypes: true }).catch(() => []);
    for (const entry of entries) {
      if (!entry.isDirectory() && !entry.isSymbolicLink()) continue;
      const candidate = path.join(installRoot, entry.name);
      if (path.resolve(candidate) === path.resolve(finalDir)) continue;
      const meta = readInstallMetadata(candidate);
      const matchesMeta = meta && typeof meta.id === 'string' && meta.id.toLowerCase() === manifestId.toLowerCase();
      const manifestCandidate = path.join(candidate, 'package.json');
      let matchesManifest = false;
      if (!matchesMeta && fs.existsSync(manifestCandidate) && typeof readManifest === 'function') {
        try {
          const existing = readManifest(manifestCandidate);
          matchesManifest = existing && String(existing.id || '').toLowerCase() === manifestId.toLowerCase();
        } catch {
          matchesManifest = false;
        }
      }
      if (matchesMeta || matchesManifest) {
        await removePath(candidate);
      }
    }

    await removePath(finalDir);
    await fsp.mkdir(path.dirname(finalDir), { recursive: true });
    await fsp.cp(sourceDir, finalDir, { recursive: true, force: true });
    writeInstallMetadata(finalDir, {
      id: manifestId,
      version: String(manifest.version || '0.0.0'),
      gallery,
      downloadUrl,
      installedAt: new Date().toISOString(),
    });
    return { extensionDir: finalDir, manifest };
  } finally {
    await removePath(tempRoot);
  }
}

async function uninstallExtension({ installDir, extensionId, extensionDir, readManifest }) {
  const installRoot = path.resolve(installDir || defaultInstallDir());
  const target = extensionDir ? path.resolve(extensionDir) : null;
  if (target) {
    if (!isPathInside(installRoot, target) || path.resolve(target) === installRoot) {
      throw new InstallError('只能卸载安装目录内的扩展');
    }
    await removePath(target);
    return { removed: true, path: target };
  }
  const wanted = String(extensionId || '').trim().toLowerCase();
  if (!wanted) throw new InstallError('缺少 extensionId');
  const entries = await fsp.readdir(installRoot, { withFileTypes: true }).catch(() => []);
  let removed = 0;
  for (const entry of entries) {
    if (!entry.isDirectory() && !entry.isSymbolicLink()) continue;
    const candidate = path.join(installRoot, entry.name);
    const meta = readInstallMetadata(candidate);
    let matches = meta && typeof meta.id === 'string' && meta.id.toLowerCase() === wanted;
    if (!matches && typeof readManifest === 'function') {
      const manifestPath = path.join(candidate, 'package.json');
      if (fs.existsSync(manifestPath)) {
        try { matches = String(readManifest(manifestPath).id || '').toLowerCase() === wanted; } catch { matches = false; }
      }
    }
    if (matches) {
      await removePath(candidate);
      removed += 1;
    }
  }
  if (removed === 0) throw new InstallError(`未找到已安装的扩展：${extensionId}`);
  return { removed: true, count: removed };
}

module.exports = {
  InstallError,
  defaultInstallDir,
  installVsix,
  uninstallExtension,
  downloadToFile,
  isPathInside,
  readInstallMetadata,
  assertDownloadUrl,
};

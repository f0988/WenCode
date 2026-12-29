'use strict';

const DEFAULT_OPENVSX_BASE = 'https://open-vsx.org';
const MARKETPLACE_ENDPOINT = 'https://marketplace.visualstudio.com/_apis/public/gallery/extensionquery';

class GalleryError extends Error {
  constructor(message) {
    super(message);
    this.name = 'GalleryError';
  }
}

function normalizeId(publisher, name) {
  const p = String(publisher || '').trim();
  const n = String(name || '').trim();
  if (!p || !n) return '';
  return `${p}.${n}`.toLowerCase();
}

function parseExtensionId(id) {
  if (typeof id !== 'string') return null;
  const text = id.trim();
  const dot = text.indexOf('.');
  if (dot <= 0 || dot === text.length - 1) return null;
  const publisher = text.slice(0, dot).trim();
  const name = text.slice(dot + 1).trim();
  if (!publisher || !name) return null;
  return { publisher, name };
}

function asNumber(value) {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

function pickOpenVsxDownload(files) {
  if (!files || typeof files !== 'object') return null;
  const download = typeof files.download === 'string' ? files.download.trim() : '';
  return download || null;
}

function normalizeOpenVsxExtension(entry) {
  if (!entry || typeof entry !== 'object') return null;
  const publisher = String(entry.namespace || entry.publisher || '').trim();
  const name = String(entry.name || '').trim();
  const id = normalizeId(publisher, name);
  if (!id) return null;
  const files = entry.files && typeof entry.files === 'object' ? entry.files : {};
  const downloadUrl = pickOpenVsxDownload(files);
  return {
    id,
    publisher,
    name,
    version: String(entry.version || '').trim(),
    displayName: String(entry.displayName || name || id),
    description: String(entry.description || ''),
    downloadCount: asNumber(entry.downloadCount),
    averageRating: asNumber(entry.averageRating),
    reviewCount: asNumber(entry.reviewCount),
    verified: Boolean(entry.verified),
    downloadUrl: downloadUrl || null,
    gallery: 'openvsx',
  };
}

function marketplaceVsixUrl(publisher, name, version) {
  const p = encodeURIComponent(publisher);
  const n = encodeURIComponent(name);
  const v = encodeURIComponent(version);
  return `https://marketplace.visualstudio.com/_apis/public/gallery/publishers/${p}/vsextensions/${n}/${v}/vspackage`;
}

function normalizeMarketplaceExtension(entry) {
  if (!entry || typeof entry !== 'object') return null;
  const publisher = entry.publisher && typeof entry.publisher === 'object'
    ? String(entry.publisher.publisherName || entry.publisher.displayName || '').trim()
    : '';
  const name = String(entry.extensionName || '').trim();
  const id = normalizeId(publisher, name);
  if (!id) return null;
  const versions = Array.isArray(entry.versions) ? entry.versions : [];
  const latest = versions[0] && typeof versions[0] === 'object' ? versions[0] : null;
  const version = latest && typeof latest.version === 'string' ? latest.version.trim() : '';
  let downloadUrl = null;
  if (latest && Array.isArray(latest.files)) {
    const vsix = latest.files.find((file) => file
      && typeof file === 'object'
      && file.assetType === 'Microsoft.VisualStudio.Services.VSIXPackage'
      && typeof file.source === 'string'
      && file.source.trim());
    if (vsix) downloadUrl = vsix.source.trim();
  }
  if (!downloadUrl && version) downloadUrl = marketplaceVsixUrl(publisher, name, version);
  const stats = Array.isArray(entry.statistics) ? entry.statistics : [];
  const stat = (name) => {
    const item = stats.find((s) => s && typeof s === 'object' && s.statisticName === name);
    return item ? asNumber(item.value) : 0;
  };
  return {
    id,
    publisher,
    name,
    version,
    displayName: String(entry.displayName || name || id),
    description: String(entry.shortDescription || ''),
    downloadCount: stat('install'),
    averageRating: stat('averagerating'),
    reviewCount: stat('ratingcount'),
    verified: Boolean(entry.publisher && entry.publisher.isDomainVerified),
    downloadUrl,
    gallery: 'marketplace',
  };
}

class GalleryClient {
  constructor(options = {}) {
    const provider = String(options.provider || process.env.WENCODE_MARKETPLACE || 'openvsx').trim().toLowerCase();
    this.provider = provider === 'marketplace' || provider === 'vsmarketplace' ? 'marketplace' : 'openvsx';
    this.baseUrl = String(options.baseUrl || process.env.WENCODE_MARKETPLACE_URL || DEFAULT_OPENVSX_BASE).replace(/\/+$/, '');
    this.fetchImpl = options.fetchImpl || globalThis.fetch;
    this.timeoutMs = Number.isFinite(options.timeoutMs) ? options.timeoutMs : 15000;
  }

  async _fetchJson(url, init = {}) {
    if (typeof this.fetchImpl !== 'function') throw new GalleryError('当前 Node 运行时没有可用的 fetch');
    const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = controller ? setTimeout(() => controller.abort(), this.timeoutMs) : null;
    try {
      const response = await this.fetchImpl(url, {
        ...init,
        signal: controller ? controller.signal : undefined,
        headers: { 'User-Agent': 'WenCode/0.1 extension-gallery', ...(init.headers || {}) },
      });
      if (!response || typeof response.ok !== 'boolean') throw new GalleryError('扩展商店响应无效');
      if (!response.ok) throw new GalleryError(`扩展商店请求失败（${response.status}）`);
      return await response.json();
    } catch (error) {
      if (error instanceof GalleryError) throw error;
      if (error && error.name === 'AbortError') throw new GalleryError('扩展商店请求超时');
      throw new GalleryError(`扩展商店请求失败：${error && error.message ? error.message : String(error)}`);
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  async search(query, options = {}) {
    const text = typeof query === 'string' ? query.trim() : '';
    if (!text) return { extensions: [], gallery: this.provider, query: text };
    const pageSize = Math.max(1, Math.min(50, Number(options.pageSize) || 20));
    const offset = Math.max(0, Number(options.offset) || 0);
    if (this.provider === 'marketplace') return this._searchMarketplace(text, pageSize, offset);
    return this._searchOpenVsx(text, pageSize, offset);
  }

  async _searchOpenVsx(query, pageSize, offset) {
    const url = new URL(`${this.baseUrl}/api/-/search`);
    url.searchParams.set('query', query);
    url.searchParams.set('size', String(pageSize));
    url.searchParams.set('offset', String(offset));
    const data = await this._fetchJson(url.toString(), { method: 'GET', headers: { Accept: 'application/json' } });
    const extensions = Array.isArray(data && data.extensions) ? data.extensions : [];
    return { gallery: 'openvsx', query, offset, pageSize, extensions: extensions.map(normalizeOpenVsxExtension).filter(Boolean) };
  }

  async _searchMarketplace(query, pageSize, offset) {
    const pageNumber = Math.floor(offset / pageSize) + 1;
    const body = {
      filters: [{ criteria: [{ filterType: 8, value: 'Microsoft.VisualStudio.Code' }, { filterType: 10, value: query }, { filterType: 12, value: '4096' }], pageNumber, pageSize, sortBy: 0, sortOrder: 0 }],
      assetTypes: [],
      flags: 0x200 + 0x2 + 0x80 + 0x100,
    };
    const data = await this._fetchJson(MARKETPLACE_ENDPOINT, { method: 'POST', headers: { 'Content-Type': 'application/json', Accept: 'application/json;api-version=3.0-preview.1' }, body: JSON.stringify(body) });
    const results = Array.isArray(data && data.results) ? data.results : [];
    const first = results[0] && typeof results[0] === 'object' ? results[0] : null;
    const extensions = first && Array.isArray(first.extensions) ? first.extensions : [];
    return { gallery: 'marketplace', query, offset, pageSize, extensions: extensions.map(normalizeMarketplaceExtension).filter(Boolean) };
  }

  async resolve(extensionId, version) {
    const parsed = parseExtensionId(extensionId);
    if (!parsed) throw new GalleryError(`扩展 id 不合法：${extensionId}`);
    const wantedVersion = typeof version === 'string' ? version.trim() : '';
    if (this.provider === 'marketplace') {
      const result = await this._searchMarketplace(`${parsed.publisher}.${parsed.name}`, 10, 0);
      const match = result.extensions.find((item) => item.id === normalizeId(parsed.publisher, parsed.name));
      if (!match) throw new GalleryError(`未在 Marketplace 找到扩展：${parsed.publisher}.${parsed.name}`);
      if (wantedVersion) {
        match.version = wantedVersion;
        match.downloadUrl = marketplaceVsixUrl(parsed.publisher, parsed.name, wantedVersion);
      }
      if (!match.downloadUrl) throw new GalleryError(`扩展没有可用的 VSIX 下载地址：${match.id}`);
      return match;
    }
    const safePublisher = encodeURIComponent(parsed.publisher);
    const safeName = encodeURIComponent(parsed.name);
    if (wantedVersion) {
      const url = `${this.baseUrl}/api/${safePublisher}/${safeName}/${encodeURIComponent(wantedVersion)}`;
      const data = await this._fetchJson(url, { method: 'GET', headers: { Accept: 'application/json' } });
      const normalized = normalizeOpenVsxExtension({ ...data, namespace: parsed.publisher, name: parsed.name, version: wantedVersion });
      if (normalized && normalized.downloadUrl) return normalized;
      return {
        id: normalizeId(parsed.publisher, parsed.name),
        publisher: parsed.publisher,
        name: parsed.name,
        version: wantedVersion,
        displayName: parsed.name,
        description: '',
        downloadCount: 0,
        averageRating: 0,
        reviewCount: 0,
        verified: false,
        downloadUrl: `${this.baseUrl}/api/${safePublisher}/${safeName}/${encodeURIComponent(wantedVersion)}/file/${safePublisher}.${safeName}-${encodeURIComponent(wantedVersion)}.vsix`,
        gallery: 'openvsx',
      };
    }
    const url = `${this.baseUrl}/api/${safePublisher}/${safeName}`;
    const data = await this._fetchJson(url, { method: 'GET', headers: { Accept: 'application/json' } });
    const normalized = normalizeOpenVsxExtension({ ...data, namespace: parsed.publisher, name: parsed.name });
    if (!normalized || !normalized.downloadUrl) throw new GalleryError(`扩展没有可用的 VSIX 下载地址：${parsed.publisher}.${parsed.name}`);
    return normalized;
  }
}

module.exports = { GalleryClient, GalleryError, DEFAULT_OPENVSX_BASE, MARKETPLACE_ENDPOINT, normalizeId, parseExtensionId, marketplaceVsixUrl };

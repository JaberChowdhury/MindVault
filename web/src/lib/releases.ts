/* Shared release data shaping + safe rendering.
   Used at build time (Astro frontmatter) and in the browser for the
   rate-limit-friendly refresh on /releases/. Pure functions only. */

export interface ReleaseAsset {
  name: string;
  size: number;
  download_count: number;
  browser_download_url: string;
}

export interface Release {
  tag_name: string;
  name: string;
  body: string;
  html_url: string;
  published_at: string;
  prerelease: boolean;
  draft: boolean;
  assets: ReleaseAsset[];
}

export type OsKey = 'linux' | 'windows' | 'macos' | 'android' | 'other' | 'checksums';

export const OS_LABEL: Record<OsKey, string> = {
  linux: 'Linux',
  windows: 'Windows',
  macos: 'macOS',
  android: 'Android',
  other: 'Other files',
  checksums: 'Checksums',
};

const OS_ORDER: OsKey[] = ['linux', 'windows', 'macos', 'android', 'other', 'checksums'];

/* Only real version releases belong on the site. The repo also hosts
   website-assets-* prereleases that carry screenshots, not the app. */
export function isVersionRelease(r: Release): boolean {
  return !r.draft && /^v\d+\.\d+/.test(r.tag_name);
}

/* MD: no AI contributor credit on the site, whatever GitHub bodies say. */
export function stripAiContributor(body: string): string {
  return body
    .replace(/(### Contributors\s*\n\s*[^\n]*?),\s*Muse\b/g, '$1')
    .replace(/### Contributors\s*\n\s*Muse\s*\n/g, '');
}

export function normalizeReleases(raw: unknown): Release[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .filter((r): r is Record<string, unknown> => !!r && typeof r === 'object')
    .map((r) => ({
      tag_name: String(r.tag_name ?? ''),
      name: String(r.name ?? r.tag_name ?? ''),
      body: stripAiContributor(String(r.body ?? '')),
      html_url: String(r.html_url ?? ''),
      published_at: String(r.published_at ?? ''),
      prerelease: r.prerelease === true,
      draft: r.draft === true,
      assets: (Array.isArray(r.assets) ? r.assets : []).map((a) => {
        const asset = (a ?? {}) as Record<string, unknown>;
        return {
          name: String(asset.name ?? ''),
          size: Number(asset.size ?? 0),
          download_count: Number(asset.download_count ?? 0),
          browser_download_url: String(asset.browser_download_url ?? ''),
        };
      }),
    }))
    .filter(isVersionRelease)
    .sort((a, b) => b.published_at.localeCompare(a.published_at));
}

export function assetOs(name: string): OsKey {
  const n = name.toLowerCase();
  if (n === 'sha256sums' || n.endsWith('.sha256') || n.endsWith('.sig')) return 'checksums';
  if (n.includes('linux') || n.endsWith('.appimage') || n.endsWith('.deb') || n.endsWith('.rpm')) return 'linux';
  if (n.includes('windows') || n.endsWith('.exe') || n.endsWith('.msi')) return 'windows';
  if (n.includes('macos') || n.includes('darwin') || n.endsWith('.dmg')) return 'macos';
  if (n.includes('android') || n.endsWith('.apk')) return 'android';
  return 'other';
}

/* Human label + why you would pick it. Recommended file sorts first. */
export function assetKind(name: string): { label: string; note: string; rank: number } {
  const n = name.toLowerCase();
  if (n.endsWith('.appimage')) return { label: 'AppImage', note: 'Runs on most Linux distributions, no install', rank: 0 };
  if (n.endsWith('-setup.exe')) return { label: 'Setup', note: 'Installer, no administrator rightsistrator rights needed', rank: 0 };
  if (n.endsWith('.deb')) return { label: 'Debian package', note: 'Debian and Ubuntu', rank: 1 };
  if (n.endsWith('.rpm')) return { label: 'RPM package', note: 'Fedora and openSUSE', rank: 2 };
  if (n.endsWith('.zip')) return { label: 'Portable zip', note: 'Unzip and run, nothing installed', rank: 1 };
  if (n.endsWith('.tar.gz') && n.includes('macos')) return { label: 'macOS archive', note: 'Apple silicon, unsigned', rank: 0 };
  if (n.endsWith('.tar.gz')) return { label: 'Tar archive', note: 'Binaries for manual install', rank: 3 };
  if (n.endsWith('.apk')) return { label: 'Android APK', note: 'Historical build, Android is not released anymore', rank: 0 };
  if (n === 'sha256sums') return { label: 'SHA256SUMS', note: 'Verify your download against these hashes', rank: 0 };
  return { label: name, note: '', rank: 4 };
}

export interface AssetGroup { os: OsKey; assets: ReleaseAsset[] }

export function groupAssets(release: Release): AssetGroup[] {
  const byOs = new Map<OsKey, ReleaseAsset[]>();
  for (const asset of release.assets) {
    const os = assetOs(asset.name);
    byOs.set(os, [...(byOs.get(os) ?? []), asset]);
  }
  return OS_ORDER
    .filter((os) => byOs.has(os))
    .map((os) => ({
      os,
      assets: [...(byOs.get(os) ?? [])].sort(
        (a, b) => assetKind(a.name).rank - assetKind(b.name).rank || a.name.localeCompare(b.name),
      ),
    }));
}

export function formatSize(bytes: number): string {
  if (!bytes) return '';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB'];
  let value = bytes / 1024;
  let unit = units[0];
  for (let i = 1; i < units.length && value >= 1024; i += 1) {
    value /= 1024;
    unit = units[i];
  }
  return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${unit}`;
}

export function formatDate(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' });
}

export function escapeHtml(text: string): string {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
}

function safeUrl(url: string): string | null {
  try {
    const parsed = new URL(url);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:' ? parsed.href : null;
  } catch {
    return null;
  }
}

/* Inline markdown on already-escaped text: code, bold, links, bare URLs. */
function inline(escaped: string): string {
  return escaped
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/\[([^\]]+)\]\((https?:[^)\s]+)\)/g, (_m, label, url) => {
      const href = safeUrl(url.replaceAll('&amp;', '&'));
      return href ? `<a href="${escapeHtml(href)}">${label}</a>` : label;
    })
    .replace(/(^|\s)(https?:\/\/[^\s<]+)/g, (_m, pre, url) => {
      const href = safeUrl(url.replaceAll('&amp;', '&'));
      return href ? `${pre}<a href="${escapeHtml(href)}">${url}</a>` : `${pre}${url}`;
    });
}

/* Small safe markdown renderer for release notes. HTML in the source is
   escaped, never passed through. Handles what GitHub release bodies use:
   headings, lists, blockquotes (incl. [!WARNING]), code fences, tables,
   rules and paragraphs. */
export function renderMarkdown(source: string): string {
  const text = source.replace(/<!--[\s\S]*?-->/g, '').trim();
  if (!text) return '';
  const lines = text.split('\n');
  const out: string[] = [];
  let list: string[] | null = null;
  let quote: string[] | null = null;
  let fence: string[] | null = null;
  let table: string[][] | null = null;

  const flushList = () => {
    if (list) out.push(`<ul>${list.map((item) => `<li>${inline(escapeHtml(item))}</li>`).join('')}</ul>`);
    list = null;
  };
  const flushQuote = () => {
    if (quote) {
      const joined = quote.join(' ').replace(/^\[!(WARNING|NOTE|IMPORTANT)\]\s*/i, '');
      out.push(`<div class="limit"><p>${inline(escapeHtml(joined))}</p></div>`);
    }
    quote = null;
  };
  const flushTable = () => {
    if (table && table.length) {
      const [head, ...rows] = table;
      out.push(
        `<div class="tablewrap stock"><table class="compare"><thead><tr>${head.map((c) => `<th scope="col">${inline(escapeHtml(c))}</th>`).join('')}</tr></thead>` +
        `<tbody>${rows.map((row) => `<tr>${row.map((c) => `<td>${inline(escapeHtml(c))}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`,
      );
    }
    table = null;
  };
  const flushAll = () => { flushList(); flushQuote(); flushTable(); };

  for (const rawLine of lines) {
    const line = rawLine.replace(/\r$/, '');
    if (fence) {
      if (line.startsWith('```')) {
        out.push(`<pre><code>${escapeHtml(fence.join('\n'))}</code></pre>`);
        fence = null;
      } else fence.push(line);
      continue;
    }
    if (line.startsWith('```')) { flushAll(); fence = []; continue; }
    if (!line.trim()) { flushAll(); continue; }

    const heading = line.match(/^(#{1,4})\s+(.*)$/);
    if (heading) {
      flushAll();
      const level = Math.min(heading[1].length + 2, 5);
      out.push(`<h${level}>${inline(escapeHtml(heading[2].trim()))}</h${level}>`);
      continue;
    }
    if (/^\s*(-{3,}|\*{3,})\s*$/.test(line)) { flushAll(); out.push('<hr />'); continue; }
    if (line.startsWith('>')) {
      flushList(); flushTable();
      (quote ??= []).push(line.replace(/^>\s?/, '').trim());
      continue;
    }
    const item = line.match(/^\s*[-*]\s+(.*)$/);
    if (item) {
      flushQuote(); flushTable();
      (list ??= []).push(item[1].trim());
      continue;
    }
    if (line.trim().startsWith('|') && line.trim().endsWith('|')) {
      const cells = line.trim().slice(1, -1).split('|').map((c) => c.trim());
      if (cells.every((c) => /^:?-{2,}:?$/.test(c))) continue;
      flushList(); flushQuote();
      (table ??= []).push(cells);
      continue;
    }
    flushAll();
    out.push(`<p>${inline(escapeHtml(line.trim()))}</p>`);
  }
  if (fence) out.push(`<pre><code>${escapeHtml(fence.join('\n'))}</code></pre>`);
  flushAll();
  return out.join('\n');
}

export function assetRowHtml(asset: ReleaseAsset, recommended: boolean): string {
  const kind = assetKind(asset.name);
  const href = safeUrl(asset.browser_download_url);
  const downloads = asset.download_count > 0
    ? `<span class="asset-dl fig">${asset.download_count} download${asset.download_count === 1 ? '' : 's'}</span>`
    : '';
  return `<li class="asset${recommended ? ' asset--recommended' : ''}">
    <div class="asset-main">
      <span class="asset-kind">${escapeHtml(kind.label)}${recommended ? ' <span class="asset-tag">Recommended</span>' : ''}</span>
      <span class="asset-name fig">${escapeHtml(asset.name)}</span>
      ${kind.note ? `<span class="asset-note">${escapeHtml(kind.note)}</span>` : ''}
    </div>
    <div class="asset-side">
      <span class="asset-size fig">${formatSize(asset.size)}</span>${downloads}
      ${href ? `<a class="btn ${recommended ? 'btn--ink' : 'btn--card'} btn--small" href="${escapeHtml(href)}" download><svg class="icon" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4v11m0 0 4.5-4.5M12 15 7.5 10.5"/><path d="M4.5 19.5h15"/></svg> Download</a>` : ''}
    </div>
  </li>`;
}

export function assetGroupsHtml(release: Release): string {
  return groupAssets(release)
    .map((group) => `<div class="asset-group" data-os-group="${group.os}">
      <h3>${OS_LABEL[group.os]}</h3>
      <ul class="assets">${group.assets.map((a, i) => assetRowHtml(a, i === 0 && group.os !== 'checksums')).join('')}</ul>
    </div>`)
    .join('\n');
}

export function releaseHtml(release: Release, latest: boolean): string {
  const totalDownloads = release.assets.reduce((sum, a) => sum + a.download_count, 0);
  const flags = [
    latest ? '<span class="rel-tag rel-tag--latest">Latest</span>' : '',
    release.prerelease ? '<span class="rel-tag">Pre-release</span>' : '',
  ].join('');
  const github = safeUrl(release.html_url);
  return `<article class="release stock" id="${escapeHtml(release.tag_name)}">
    <header class="rel-head">
      <h2>${escapeHtml(release.name || release.tag_name)} ${flags}</h2>
      <p class="rel-meta fig">${formatDate(release.published_at)}${totalDownloads ? ` · ${totalDownloads} downloads` : ''}${github ? ` · <a href="${escapeHtml(github)}">On GitHub</a>` : ''}</p>
    </header>
    ${release.body.length > 6000
      ? `<details class="rel-notes"><summary>Full changelog (${Math.round(release.body.length / 1000)}k characters, includes earlier history)</summary>${renderMarkdown(release.body)}</details>`
      : `<div class="rel-notes">${renderMarkdown(release.body)}</div>`}
    <div class="rel-files"><h3 class="rel-files-title">Files</h3>${assetGroupsHtml(release)}</div>
  </article>`;
}

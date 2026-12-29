/* Refresh src/data/releases-snapshot.json from the GitHub API.
   Run by hand (or in CI) when a release ships: node scripts/update-releases-snapshot.mjs
   The snapshot is the build-time fallback so the site never depends on
   GitHub being reachable, and visitors never spend API quota. */
import { writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const API = 'https://api.github.com/repos/JaberChowdhury/MindVault/releases?per_page=100';
const out = join(dirname(fileURLToPath(import.meta.url)), '..', 'src', 'data', 'releases-snapshot.json');

// Authenticate when a token exists (CI sets GH_TOKEN): unauthenticated
// calls share the runner IP's 60/hr limit and 403'd, leaving the site
// a release behind. Retry 403/429/5xx with backoff, honour Retry-After.
const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;
let res;
for (let attempt = 0; ; attempt++) {
  res = await fetch(API, { headers: {
    Accept: 'application/vnd.github+json', 'User-Agent': 'mindvault-website',
    ...(token ? { Authorization: `Bearer ${token}` } : {}),
  }});
  if (res.ok || attempt >= 3 || ![403, 429, 500, 502, 503].includes(res.status)) break;
  const wait = Math.min(60, Number(res.headers.get('retry-after')) || 2 ** attempt * 5);
  console.warn(`GitHub API ${res.status}, retrying in ${wait}s`);
  await new Promise((r) => setTimeout(r, wait * 1000));
}
if (!res.ok) throw new Error(`GitHub API ${res.status}`);
const raw = await res.json();

const releases = raw
  .filter((r) => !r.draft && /^v\d+\.\d+/.test(r.tag_name))
  .map((r) => ({
    tag_name: r.tag_name,
    name: r.name ?? r.tag_name,
    body: (r.body ?? '').replace(/(### Contributors\s*\n\s*[^\n]*?),\s*Muse\b/g, '$1').replace(/### Contributors\s*\n\s*Muse\s*\n/g, ''),
    html_url: r.html_url,
    published_at: r.published_at,
    prerelease: r.prerelease === true,
    draft: false,
    assets: (r.assets ?? []).map((a) => ({
      name: a.name,
      size: a.size,
      download_count: a.download_count,
      browser_download_url: a.browser_download_url,
    })),
  }))
  .sort((a, b) => b.published_at.localeCompare(a.published_at));

await writeFile(out, `${JSON.stringify({ fetched_at: new Date().toISOString(), releases }, null, 2)}\n`);
console.log(`wrote ${releases.length} releases to ${out}`);

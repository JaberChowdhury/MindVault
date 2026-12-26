/* Client-side auto-update for download + releases pages.
   Static HTML already contains build-time data. This renders any newer
   cached payload instantly, then checks GitHub at most once per 6h per
   browser with If-None-Match (304 does not count against rate limit).
   New release appears with no redeploy and no manual edit. */
import { normalizeReleases, type Release } from './releases.ts';

const KEY = 'mindvault-releases-v2';
const TTL = 6 * 60 * 60 * 1000;
const API = 'https://api.github.com/repos/JaberChowdhury/MindVault/releases?per_page=100';

interface Cache { etag?: string; at?: number; releases?: Release[] }

function readCache(): Cache {
  try { return JSON.parse(localStorage.getItem(KEY) ?? '{}'); } catch { return {}; }
}
function writeCache(c: Cache) {
  try { localStorage.setItem(KEY, JSON.stringify(c)); } catch { /* quota: static page stands */ }
}

export async function refreshReleases(render: (releases: Release[], fresh: boolean) => void): Promise<void> {
  const cached = readCache();
  const cachedReleases = normalizeReleases(cached.releases ?? []);
  if (cachedReleases.length) render(cachedReleases, false);
  if (cached.at && Date.now() - cached.at < TTL) return;
  try {
    const headers: Record<string, string> = { Accept: 'application/vnd.github+json' };
    if (cached.etag) headers['If-None-Match'] = cached.etag;
    const res = await fetch(API, { headers });
    const etag = res.headers.get('etag') ?? cached.etag;
    if (res.status === 304) { writeCache({ ...cached, etag, at: Date.now() }); return; }
    if (!res.ok) { writeCache({ ...cached, at: Date.now() - TTL + 15 * 60 * 1000 }); return; } /* retry in 15m, not every load */
    const releases = normalizeReleases(await res.json());
    if (!releases.length) return;
    writeCache({ etag, at: Date.now(), releases });
    render(releases, true);
  } catch { writeCache({ ...cached, at: Date.now() - TTL + 15 * 60 * 1000 }); /* offline/blocked: built page stands, retry in 15m */ }
}

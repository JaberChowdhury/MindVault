/* Build-time release data. One unauthenticated GitHub API call per deploy
   (Vercel build), never per visitor. If GitHub is unreachable or rate
   limited at build time, the committed snapshot is used instead, so the
   page always renders. Refresh the snapshot with
   `node scripts/update-releases-snapshot.mjs`. */
import snapshot from '../data/releases-snapshot.json';
import { normalizeReleases, type Release } from './releases';

const API = 'https://api.github.com/repos/JaberChowdhury/MindVault/releases?per_page=100';

export interface ReleaseData {
  releases: Release[];
  source: 'github-build' | 'snapshot';
  fetchedAt: string;
}

let cached: Promise<ReleaseData> | null = null;

export function getReleases(): Promise<ReleaseData> {
  cached ??= (async (): Promise<ReleaseData> => {
    try {
      const res = await fetch(API, {
        headers: { Accept: 'application/vnd.github+json', 'User-Agent': 'mindvault-website' },
        signal: AbortSignal.timeout(10_000),
      });
      if (!res.ok) throw new Error(`GitHub API ${res.status}`);
      const releases = normalizeReleases(await res.json());
      if (!releases.length) throw new Error('GitHub API returned no version releases');
      return { releases, source: 'github-build', fetchedAt: new Date().toISOString() };
    } catch {
      return {
        releases: normalizeReleases(snapshot.releases),
        source: 'snapshot',
        fetchedAt: snapshot.fetched_at,
      };
    }
  })();
  return cached;
}

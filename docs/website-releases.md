# Website releases auto-update

No manual step per release.

- Download and releases pages render build-time GitHub data, then
  self-refresh in the browser: cached payload renders instantly, GitHub
  is checked at most once per 6 hours per browser with `If-None-Match`
  (304 responses do not count against the rate limit). A new release
  appears without a redeploy.
- The release workflow refreshes `web/src/data/releases-snapshot.json`
  after publishing and commits it to `main` (build-time fallback).
- Optional instant redeploy, one-time setup: Vercel project ->
  Settings -> Git -> Deploy Hooks -> create a hook for `main`, then add
  its URL as the GitHub repo secret `VERCEL_DEPLOY_HOOK`
  (Settings -> Secrets and variables -> Actions). The release workflow
  POSTs it after publishing when present; absent, it is skipped.

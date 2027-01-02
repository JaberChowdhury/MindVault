# MindVault website

Astro static site, live at https://jaberchowdhury.github.io/MindVault/ (GitHub Pages).

```sh
cd web
npm install
npm run dev     # local preview
npm run build   # dist/
```

## Deploy

GitHub Pages, free. `.github/workflows/pages.yml` builds `web/` and
deploys on every push to `main` that touches `web/`. The site lives
under the `/MindVault` base path (`astro.config.mjs`); internal links
use `import.meta.env.BASE_URL`. Moved off Vercel 2026-12-30 after the
free tier hit its limit and returned 402.

## Content rules

Every claim on the page must be checkable in this repo (README, roadmap,
docs). Benchmark numbers may appear only with their method and caveats beside
them, linking `docs/benchmarks.md` (MD directed 2026-12-26).
Design: Hallmark Coral material (warm grey paper, felt desk, cotton
stationery, General Sans, letterpress cards; coral only as the pressed
settled word), chosen by MD 2026-12-26 from usehallmark.com/themes/coral.
Hallmark gates apply: no gradient text, no eyebrow or tracked-caps labels,
no middle-dot meta strings, no em dashes in copy.

Honesty rules (2026-12-25): desktop first; LAN sync is the v0.0.7 headline;
v0.0.8 is the current desktop release. Mobile is parked (tried,
not good enough) — say so plainly, never imply an app is coming. macOS
release archives have lagged and there is no Flatpak yet; Linux/Windows are
the reliable downloads. Screenshots are real app captures of demo/seed
vaults only — never personal vaults, never AI-generated.

## Screenshots + CDN plan

All screenshots are fresh captures from the current release (v0.0.8,
2026-12-26), optimized WebP (1600px, q72), hosted off git as GitHub Release assets (`website-assets-v2`, 23 WebP: 15 from v1 plus core-plugins, mcp-log, pdf-export, version-history, terminal, dataview, source-mode, reading-mode); IMG in src/data.ts points there. All 23 URLs verified 200 on 2026-12-26.
Old screenshots must never be reused — recapture on each redesign.

To move images off git (keeps the repo small), host them as GitHub
Release assets — free, versioned, same repo, no third-party ToS risk:

```sh
gh release create website-assets-vN --prerelease \
  --title "Website assets vN" --notes "Screenshots for web/ (not an app release)" *.webp
```

Then set `IMG` in `src/data.ts` to
`https://github.com/JaberChowdhury/MindVault/releases/download/website-assets-vN`,
rebuild, and verify every image URL returns 200. Pages: home, /features/, /benchmark/, /download/ (Astro view transitions, Coral motion only).
Bump the tag (`website-assets-v2`, …) whenever screenshots are recaptured —
never overwrite assets in place, so old deploys keep working.


## Architecture
Astro + React islands + macbetter (HIG). Feature-based: `src/components/{ui,layout,sections,react}`, `src/features/{releases,download}`, `src/lib`, `src/data`, `src/types`, `src/styles` (tokens). Dark/light via `data-scheme`, persisted. Performance budget: static pages, 1 React island (theme toggle), JS <120KB gzip target. Automation: releases snapshot script, website-assets CDN screenshots, Pages on `web/**`.

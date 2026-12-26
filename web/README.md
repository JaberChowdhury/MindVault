# MindVault website

Astro static site. Not deployed yet — MD will deploy on Vercel.

```sh
cd web
npm install
npm run dev     # local preview
npm run build   # dist/
```

## Deploy on Vercel (when ready)

1. Import `JaberChowdhury/MindVault` in Vercel.
2. **Root Directory: `web`** — this is the one setting that matters;
   framework (Astro), build command and output (`dist`) are in `vercel.json`.
3. Deploy. Then set `site` in `astro.config.mjs` to the production domain.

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
2026-12-26), optimized WebP (1600px, q72), hosted off git as GitHub Release assets (`website-assets-v1`); IMG in src/pages/index.astro points there.
Old screenshots must never be reused — recapture on each redesign.

To move images off git (keeps the repo small), host them as GitHub
Release assets — free, versioned, same repo, no third-party ToS risk:

```sh
gh release create website-assets-v1 --prerelease \
  --title "Website assets v1" --notes "Screenshots for web/ (not an app release)"
gh release upload website-assets-v1 web/public/images/*.webp
```

Then set `IMG` in `src/pages/index.astro` to
`https://github.com/JaberChowdhury/MindVault/releases/download/website-assets-v1`,
delete `web/public/images/`, rebuild, and verify every image URL returns 200.
Bump the tag (`website-assets-v2`, …) whenever screenshots are recaptured —
never overwrite assets in place, so old deploys keep working.

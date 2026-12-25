# MindVault website

Astro static site. Not deployed yet — MD will deploy on Vercel.

```sh
cd www/web
npm install
npm run dev     # local preview
npm run build   # dist/
```

## Deploy on Vercel (when ready)

1. Import `JaberChowdhury/MindVault` in Vercel.
2. **Root Directory: `www/web`** — this is the one setting that matters;
   framework (Astro), build command and output (`dist`) are in `vercel.json`.
3. Deploy. Then set `site` in `astro.config.mjs` to the production domain.

## Content rules

Every claim on the page must be checkable in this repo (README, roadmap,
docs). No benchmark numbers on the page — link `docs/benchmarks.md` instead.
Design is our own; DBDelve's site was inspiration for tone (plain, specific),
not a template — no code, assets or text copied.

Honesty rules (2026-12-25): desktop first; LAN sync is the v0.0.7 headline;
v0.0.8 is in-progress patch work, not a download. Mobile is parked (tried,
not good enough) — say so plainly, never imply an app is coming. macOS
release archives have lagged and there is no Flatpak yet; Linux/Windows are
the reliable downloads. Screenshots are real app captures of demo/seed
vaults only — never personal vaults, never AI-generated.

# MindVault website

Astro static site for MindVault, deployed to GitHub Pages
(https://jaberchowdhury.github.io/MindVault/) by `.github/workflows/pages.yml`
on pushes to `main` that touch `www/web/**`.

```sh
cd www/web
npm install
npm run dev     # local preview
npm run build   # dist/
```

One-time setup: repo Settings → Pages → Source: **GitHub Actions**.
Drop `base` in `astro.config.mjs` when a custom domain is attached.

Page structure inspired by https://dbdelve.github.io/ (DBDelve, GPL-3.0);
all code, copy and assets here are original to MindVault (MIT).

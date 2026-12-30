import { defineConfig } from 'astro/config';

// Static site on GitHub Pages (free, no bandwidth cap at this size).
// Project site, so everything lives under the /MindVault base path;
// internal links use import.meta.env.BASE_URL.
export default defineConfig({
  site: 'https://jaberchowdhury.github.io',
  base: '/MindVault',
  prefetch: false,
});

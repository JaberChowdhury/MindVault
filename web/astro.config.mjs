import { defineConfig } from 'astro/config';
import react from '@astrojs/react';
import sitemap from '@astrojs/sitemap';
export default defineConfig({site:'https://jaberchowdhury.github.io',base:'/MindVault',prefetch:false,integrations:[react(),sitemap()]});

import { defineConfig } from 'astro/config';

// Static site, deployed on Vercel with root directory `web`.
// Set `site` once the production domain is known.
export default defineConfig({
  // No link prefetching: every prefetched page is a CDN request.
  prefetch: false,
});

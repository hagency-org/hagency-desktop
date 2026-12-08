import { defineConfig } from 'astro/config';
import react from '@astrojs/react';

const site = new URL(process.env.SITE_URL || 'http://localhost:4330/');
const base = site.pathname.endsWith('/') ? site.pathname : `${site.pathname}/`;

export default defineConfig({
  site: site.origin,
  base,
  output: 'static',
  integrations: [react()],
  trailingSlash: 'always',
  devToolbar: { enabled: false },
  markdown: {
    shikiConfig: {
      themes: {
        dark: 'github-dark-default',
        light: 'github-light-default',
      },
      wrap: true,
    },
  },
});

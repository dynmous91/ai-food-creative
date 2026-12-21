import { defineConfig } from 'vite';

export default defineConfig({
  // The content security policy only allows files, so nothing may be inlined.
  build: {
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    rollupOptions: { input: ['index.html', 'review.html'] },
  },
  server: { proxy: { '/v1': 'http://127.0.0.1:8090', '/review/v1': 'http://127.0.0.1:8091' } },
});

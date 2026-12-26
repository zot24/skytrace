import { defineConfig } from 'vite';

export default defineConfig({
  // Names the service worker's cache, so a new build drops the files of the one before.
  define: { __BUILD_ID__: JSON.stringify(Date.now().toString(36)) },
  // Relative URLs, so the built app can be served from any path.
  base: './',
  server: { host: '127.0.0.1', port: 5173 },
  preview: { host: '127.0.0.1', port: 4173 },
  build: {
    target: 'es2022',
    sourcemap: false,
    // MapLibre is the one large chunk, and it is loaded after the page's own script.
    chunkSizeWarningLimit: 1200,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('maplibre-gl') && !id.includes('maplibre-gl-worker')) return 'maplibre';
        },
      },
    },
  },
});

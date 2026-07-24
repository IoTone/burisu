import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// base './' so the built app works from any static file server (python
// http.server on the Pi, GitHub Pages, file://-adjacent setups).
export default defineConfig({
  base: './',
  plugins: [svelte()],
  build: {
    outDir: 'dist',
    chunkSizeWarningLimit: 1500,
  },
});

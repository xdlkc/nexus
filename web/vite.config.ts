import { defineConfig } from 'vite';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  plugins: [tailwindcss()],
  server: {
    port: 5173,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:3082',
        changeOrigin: true,
      },
    },
  },
  build: {
    rollupOptions: { input: { index: 'index.html', join: 'join.html' } },
    outDir: 'dist',
    emptyOutDir: true,
  },
});

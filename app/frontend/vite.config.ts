import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const BACKEND = 'http://127.0.0.1:8765';

// Dev 服务器：/api（含 WebSocket /api/ws）、/files、/plugins 全部代理到 Rust 后端 8765。
export default defineConfig({
  plugins: [svelte()],
  server: {
    port: 5173,
    strictPort: false,
    proxy: {
      '/api': {
        target: BACKEND,
        changeOrigin: true,
        ws: true,
      },
      '/files': {
        target: BACKEND,
        changeOrigin: true,
      },
      '/plugins': {
        target: BACKEND,
        changeOrigin: true,
      },
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    sourcemap: false,
  },
});

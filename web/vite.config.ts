import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// WinIsland's renderer is loaded from the Tauri custom protocol in production
// and from the Vite dev server (or plain `vite preview`) during development.
export default defineConfig({
  plugins: [react()],
  base: './',
  clearScreen: false,
  server: { host: '127.0.0.1', port: 1420, strictPort: true },
  preview: { host: '127.0.0.1', port: 4173, strictPort: true },
  build: {
    target: 'chrome110',
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
  },
});


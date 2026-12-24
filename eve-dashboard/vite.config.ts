import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// Config du template Mix, adaptée Tauri : port fixe (devUrl), src-tauri hors watch.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**'] },
  },
});

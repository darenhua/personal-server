import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// In dev (`npm run dev`), forward API, WebSocket and webhook calls to the
// Rust hub on :8080 so the React app works with hot reload.
// In production the hub serves the built `dist/` itself, same origin.
export default defineConfig({
  plugins: [react()],
  server: {
    host: true,
    proxy: {
      '/api': 'http://localhost:8080',
      '/hooks': 'http://localhost:8080',
      '/ws': { target: 'ws://localhost:8080', ws: true },
    },
  },
})

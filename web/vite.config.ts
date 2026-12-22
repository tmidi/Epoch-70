/// <reference types="vitest/config" />
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  plugins: [react()],
  server: {
    // Loopback only. `localhost` could resolve to ::1 alone.
    host: '127.0.0.1',
    // Fail instead of moving to another port when 5173 is taken.
    strictPort: true,
  },
  test: {
    environment: 'jsdom',
  },
})

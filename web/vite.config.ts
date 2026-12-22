/// <reference types="vitest/config" />
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  plugins: [react()],
  server: {
    // Loopback only, for a server started on the host. `localhost` could resolve
    // to ::1 alone. The container of `just dev` passes `--host 0.0.0.0`, and
    // Compose decides who reaches it.
    host: '127.0.0.1',
    // Fail instead of moving to another port when 5173 is taken.
    strictPort: true,
  },
  test: {
    environment: 'jsdom',
  },
})

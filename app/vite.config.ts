import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// The desktop app and `testlung serve --web` use the built files; `bun run dev` serves them
// on port 1420 for a browser, using `testlung serve --origin http://localhost:1420`.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  build: { target: 'es2022', outDir: 'dist', emptyOutDir: true },
});

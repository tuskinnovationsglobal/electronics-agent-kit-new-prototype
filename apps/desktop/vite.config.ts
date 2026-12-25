/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Port 1420 matches `build.devUrl` in src-tauri/tauri.conf.json.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  // The build identity the release workflow sets (src/version.ts); nothing else is exposed.
  envPrefix: ["VITE_", "EAK_RELEASE_VERSION", "EAK_COMMIT", "EAK_BUILD_DATE"],
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  build: {
    // Low-memory development (docs/dev/LOW_MEMORY_DEVELOPMENT.md): no source maps in the packaged
    // app and no gzip-size pass over every chunk.
    sourcemap: false,
    reportCompressedSize: false,
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    // Async test utilities get extra room on the slow shared laptop (src/test-setup.ts).
    setupFiles: ["./src/test-setup.ts"],
    testTimeout: 15000,
    // Forked processes, at most 2 at once (override: `vitest run --maxWorkers=N`).
    // Vitest blanks every stylesheet import by default, including `?raw` ones; the layout
    // regression tests read the real rules of styles.css through `?raw`.
    css: { include: [/\.css\?raw$/] },
    pool: "forks",
    maxWorkers: 2,
  },
});

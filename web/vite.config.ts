/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  server: {
    host: true,
    port: 5173,
    proxy: {
      "/health": "http://127.0.0.1:12000",
      "/ws": {
        target: "ws://127.0.0.1:12000",
        ws: true,
      },
    },
  },
  build: {
    // Android WebView 83 is still common on Android 10 devices; es2022 leaves
    // private class methods (#m()) that Chrome 83 cannot parse (SyntaxError,
    // blank page). Lower the syntax so esbuild transpiles them away.
    target: "es2019",
  },
  test: {
    environment: "node",
    testTimeout: 60_000,
    hookTimeout: 60_000,
  },
});
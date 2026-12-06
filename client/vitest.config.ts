import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [svelte()],
  resolve: { conditions: ["browser"] },
  test: {
    environment: "happy-dom",
    // Keep forks so vi.stubEnv("TZ", ...) works per worker in conversation.test.ts.
    pool: "forks",
    maxWorkers: 2,
    setupFiles: ["./src/test-setup.ts"],
  },
});

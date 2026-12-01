import { defineConfig } from "vitest/config";

/**
 * Shared Vitest config for packages to extend, e.g.:
 * `export default mergeConfig(sharedConfig, defineConfig({ ... }))`
 */
export const sharedConfig = defineConfig({
  test: {
    environment: "node",
    globals: false,
    passWithNoTests: true,
  },
});

export default sharedConfig;

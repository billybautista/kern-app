import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, externalizeDepsPlugin } from "electron-vite";

const pkg = JSON.parse(
  readFileSync(resolve(__dirname, "package.json"), "utf8"),
) as { version: string };

const appVersionDefine = {
  __KERN_APP_VERSION__: JSON.stringify(pkg.version),
};

export default defineConfig({
  main: {
    // Bundle these into out/main. electron-builder.yml only packs `out/**`,
    // so a runtime require() of electron-updater or the workspace client
    // would be missing from the packaged app. `electron` stays external.
    plugins: [
      externalizeDepsPlugin({
        exclude: ["electron-updater", "client", "protocol-ts"],
      }),
    ],
    define: appVersionDefine,
  },
  preload: {
    plugins: [externalizeDepsPlugin()],
    define: appVersionDefine,
  },
  renderer: {
    define: {
      ...appVersionDefine,
      __KERND_WEB_ENDPOINT__: JSON.stringify(null),
    },
    resolve: {
      alias: {
        "@renderer": resolve("src/renderer/src"),
      },
    },
    plugins: [
      react({
        babel: {
          plugins: ["babel-plugin-react-compiler"],
        },
      }),
      tailwindcss(),
    ],
  },
});

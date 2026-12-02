import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { webEndpointDefine } from "./src/main/web-endpoint-define";

const pkg = JSON.parse(
  readFileSync(resolve(__dirname, "package.json"), "utf8"),
) as { version: string };

export default defineConfig(({ command }) => ({
  root: resolve(__dirname, "src/renderer"),
  define: {
    __KERN_APP_VERSION__: JSON.stringify(pkg.version),
    __KERND_WEB_ENDPOINT__: JSON.stringify(
      webEndpointDefine(command, process.env),
    ),
  },
  resolve: {
    alias: {
      "@renderer": resolve(__dirname, "src/renderer/src"),
    },
  },
  server: {
    port: 5173,
    strictPort: true,
  },
  plugins: [
    react({
      babel: {
        plugins: ["babel-plugin-react-compiler"],
      },
    }),
    tailwindcss(),
  ],
}));

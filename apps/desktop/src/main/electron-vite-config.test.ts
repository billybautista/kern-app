// @vitest-environment node
import { resolveConfig } from "electron-vite";
import { describe, expect, it } from "vitest";
import webConfig from "../../vite.web.config";

// A constant missing from the Electron config throws before React mounts and
// leaves an empty window, while the web build and its browser tests still pass.
describe("electron-vite renderer config", () => {
  it("defines every constant the web renderer config defines", async () => {
    const electron = await resolveConfig({}, "build", "production");
    const web = webConfig({ command: "build", mode: "production" });

    expect(Object.keys(electron.config?.renderer?.define ?? {})).toEqual(
      expect.arrayContaining(Object.keys(web.define ?? {})),
    );
  });
});

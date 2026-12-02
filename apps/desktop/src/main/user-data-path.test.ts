import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { APP_ID, resolveUserDataPath } from "./user-data-path";

const mainDir = dirname(fileURLToPath(import.meta.url));
const desktopDir = join(mainDir, "..", "..");

describe("resolveUserDataPath", () => {
  it("matches appId in electron-builder.yml @AC-1", () => {
    const builderConfig = readFileSync(
      join(desktopDir, "electron-builder.yml"),
      "utf8",
    );
    const match = builderConfig.match(/^appId:\s*(\S+)\s*$/m);
    expect(match?.[1]).toBe(APP_ID);
    expect(APP_ID).toBe("app.kern.desktop");
  });

  it("resolves macOS Application Support userData path @AC-1", () => {
    expect(
      resolveUserDataPath("/Users/alice/Library/Application Support"),
    ).toBe(
      join("/Users/alice/Library/Application Support", "app.kern.desktop"),
    );
  });

  it("sets Electron userData before single-instance lock and whenReady @AC-1", () => {
    const mainSource = readFileSync(join(mainDir, "index.ts"), "utf8");
    const setPathCall =
      'app.setPath("userData", resolveUserDataPath(app.getPath("appData")))';
    const setPathIdx = mainSource.indexOf(setPathCall);
    const lockIdx = mainSource.indexOf("app.requestSingleInstanceLock()");
    const whenReadyIdx = mainSource.indexOf("app.whenReady()");

    expect(setPathIdx).toBeGreaterThanOrEqual(0);
    expect(lockIdx).toBeGreaterThan(setPathIdx);
    expect(whenReadyIdx).toBeGreaterThan(setPathIdx);
  });
});

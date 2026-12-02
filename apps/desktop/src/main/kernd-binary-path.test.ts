import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { resolveKerndBinaryPath } from "./kernd-binary-path";

describe("resolveKerndBinaryPath", () => {
  it("uses Resources when packaged @AC-2", () => {
    const path = resolveKerndBinaryPath({
      isPackaged: true,
      resourcesPath: "/Applications/Kern.app/Contents/Resources",
      appPath: "/Applications/Kern.app/Contents/Resources/app.asar",
    });
    expect(path).toBe(
      join("/Applications/Kern.app/Contents/Resources", "kernd"),
    );
  });

  it("uses target/debug/kernd in development @AC-2", () => {
    const appPath = "/repo/apps/desktop";
    const path = resolveKerndBinaryPath({
      isPackaged: false,
      resourcesPath: "",
      appPath,
      cargoTargetDir: null,
    });
    expect(path).toBe(join(appPath, "..", "..", "target", "debug", "kernd"));
  });

  it("respects CARGO_TARGET_DIR when set @AC-2", () => {
    const path = resolveKerndBinaryPath({
      isPackaged: false,
      resourcesPath: "",
      appPath: "/repo/apps/desktop",
      cargoTargetDir: "/custom/target",
    });
    expect(path).toBe(join("/custom/target", "debug", "kernd"));
  });
});

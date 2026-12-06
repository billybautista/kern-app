import { describe, expect, it, vi } from "vitest";

vi.mock("electron", () => ({
  Menu: {
    buildFromTemplate: (template: unknown) => template,
  },
}));

import { appMenuTemplate, buildAppMenu } from "./app-menu";
import { updateMenuCopy } from "./update-copy";

function labels(template: ReturnType<typeof appMenuTemplate>): string[] {
  const kern = template.find((item) => item.label === "Kern");
  const submenu = kern?.submenu;
  if (!Array.isArray(submenu)) {
    return [];
  }
  return submenu.flatMap((item) =>
    typeof item.label === "string" ? [item.label] : [],
  );
}

describe("application menu updates", () => {
  const originalPlatform = process.platform;

  it("hides update commands when updates are disabled", () => {
    Object.defineProperty(process, "platform", { value: "darwin" });
    const template = appMenuTemplate();
    expect(labels(template)).not.toContain(updateMenuCopy.check);
    expect(labels(template)).not.toContain(updateMenuCopy.install);
    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("adds search and, once a download is pending, install", () => {
    Object.defineProperty(process, "platform", { value: "darwin" });
    const onCheckForUpdates = vi.fn();
    const onInstallPending = vi.fn();
    const searching = appMenuTemplate({
      updatesEnabled: true,
      pendingVersion: null,
      onCheckForUpdates,
      onInstallPending,
    });
    expect(labels(searching)).toContain(updateMenuCopy.check);
    expect(labels(searching)).not.toContain(updateMenuCopy.install);

    const pending = appMenuTemplate({
      updatesEnabled: true,
      pendingVersion: "0.1.1",
      onCheckForUpdates,
      onInstallPending,
    });
    expect(labels(pending)).toContain(updateMenuCopy.install);
    const kern = pending.find((item) => item.label === "Kern");
    const submenu = kern?.submenu;
    if (!Array.isArray(submenu)) {
      throw new Error("Kern menu missing");
    }
    const check = submenu.find((item) => item.label === updateMenuCopy.check);
    const install = submenu.find(
      (item) => item.label === updateMenuCopy.install,
    );
    check?.click?.(undefined as never, undefined as never, {} as never);
    install?.click?.(undefined as never, undefined as never, {} as never);
    expect(onCheckForUpdates).toHaveBeenCalledOnce();
    expect(onInstallPending).toHaveBeenCalledOnce();
    expect(buildAppMenu()).toBeTruthy();
    Object.defineProperty(process, "platform", { value: originalPlatform });
  });
});

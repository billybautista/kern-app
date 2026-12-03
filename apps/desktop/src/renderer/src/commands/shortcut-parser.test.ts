import { describe, expect, it } from "vitest";
import {
  eventToShortcut,
  formatShortcutForDisplay,
  matchesShortcut,
  normalizeShortcut,
} from "./shortcut-parser";

describe("shortcut-parser", () => {
  it("normalizes canonical modifier order and keys", () => {
    expect(normalizeShortcut("shift+mod+k")).toBe("Mod+Shift+K");
    expect(normalizeShortcut("Mod+\\")).toBe("Mod+Backslash");
    expect(normalizeShortcut("Ctrl+Alt+p")).toBe("Ctrl+Alt+P");
    expect(normalizeShortcut("Mod")).toBeNull();
    expect(normalizeShortcut("")).toBeNull();
  });

  it("matches Mod against Meta on macOS and Ctrl elsewhere", () => {
    const macEvent = {
      key: "k",
      code: "KeyK",
      metaKey: true,
      ctrlKey: false,
      altKey: false,
      shiftKey: false,
    };
    const linuxEvent = {
      key: "k",
      code: "KeyK",
      metaKey: false,
      ctrlKey: true,
      altKey: false,
      shiftKey: false,
    };

    expect(matchesShortcut(macEvent, "Mod+K", true)).toBe(true);
    expect(matchesShortcut(macEvent, "Mod+K", false)).toBe(false);
    expect(matchesShortcut(linuxEvent, "Mod+K", false)).toBe(true);
    expect(matchesShortcut(linuxEvent, "Mod+K", true)).toBe(false);
  });

  it("matches backslash and converts KeyboardEvents into shortcuts", () => {
    const backslashEvent = {
      key: "\\",
      code: "Backslash",
      metaKey: true,
      ctrlKey: false,
      altKey: false,
      shiftKey: false,
    };
    expect(matchesShortcut(backslashEvent, "Mod+Backslash", true)).toBe(true);
    expect(eventToShortcut(backslashEvent, true)).toBe("Mod+Backslash");
    expect(formatShortcutForDisplay("Mod+Backslash", true)).toBe("⌘\\");
    expect(formatShortcutForDisplay("Mod+Backslash", false)).toBe("Ctrl+\\");
    expect(formatShortcutForDisplay("Mod+Shift+P", true)).toBe("⇧⌘P");
  });
});

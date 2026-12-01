import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("electron", () => ({
  screen: {
    getAllDisplays: vi.fn(() => [
      { workArea: { x: 0, y: 0, width: 1920, height: 1080 } },
    ]),
  },
}));

import {
  DEFAULT_BOUNDS,
  type DisplayWorkArea,
  isBoundsOnScreen,
  loadWindowBounds,
  MIN_HEIGHT,
  MIN_WIDTH,
  normalizeBounds,
  windowStatePath,
} from "./window-bounds";

const primaryDisplay: DisplayWorkArea = {
  workArea: { x: 0, y: 0, width: 1920, height: 1080 },
};

function tempUserData(): string {
  return mkdtempSync(join(tmpdir(), "kern-window-bounds-"));
}

function writeBoundsFile(userDataPath: string, contents: string): void {
  writeFileSync(windowStatePath(userDataPath), contents, "utf8");
}

describe("normalizeBounds", () => {
  it("raises width and height to the minimums @AC-4", () => {
    const normalized = normalizeBounds({
      x: 10.4,
      y: 20.6,
      width: 100,
      height: 50,
    });
    expect(normalized.width).toBe(MIN_WIDTH);
    expect(normalized.height).toBe(MIN_HEIGHT);
    expect(normalized.x).toBe(10);
    expect(normalized.y).toBe(21);
  });
});

describe("isBoundsOnScreen", () => {
  it("returns true when the center lies in an injected workArea @AC-4", () => {
    expect(
      isBoundsOnScreen(
        { x: 100, y: 100, width: MIN_WIDTH, height: MIN_HEIGHT },
        [primaryDisplay],
      ),
    ).toBe(true);
  });

  it("returns false when the center is outside all injected displays @AC-4", () => {
    expect(
      isBoundsOnScreen(
        { x: 5000, y: 5000, width: MIN_WIDTH, height: MIN_HEIGHT },
        [primaryDisplay],
      ),
    ).toBe(false);
  });
});

describe("loadWindowBounds", () => {
  const dirs: string[] = [];

  afterEach(() => {
    dirs.length = 0;
  });

  function userData(): string {
    const dir = tempUserData();
    dirs.push(dir);
    return dir;
  }

  it("returns DEFAULT_BOUNDS when the state file is missing @AC-4", () => {
    const path = userData();
    expect(
      loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
    ).toEqual(DEFAULT_BOUNDS);
  });

  it("returns DEFAULT_BOUNDS for corrupt JSON without throwing @AC-4", () => {
    const path = userData();
    writeBoundsFile(path, "{not-json");
    expect(() =>
      loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
    ).not.toThrow();
    expect(
      loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
    ).toEqual(DEFAULT_BOUNDS);
  });

  it("returns DEFAULT_BOUNDS for non-numeric, non-finite, null, and array values @AC-4", () => {
    const path = userData();
    const cases = [
      JSON.stringify({ x: "1", y: 2, width: 1280, height: 800 }),
      JSON.stringify({ x: Number.NaN, y: 2, width: 1280, height: 800 }),
      JSON.stringify({
        x: 1,
        y: Number.POSITIVE_INFINITY,
        width: 1280,
        height: 800,
      }),
      JSON.stringify({ x: null, y: 2, width: 1280, height: 800 }),
      JSON.stringify([120, 80, 1280, 800]),
    ];

    for (const contents of cases) {
      writeBoundsFile(path, contents);
      expect(
        loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
      ).toEqual(DEFAULT_BOUNDS);
    }
  });

  it("returns DEFAULT_BOUNDS when below-minimum size normalizes off every screen @AC-4", () => {
    const path = userData();
    writeBoundsFile(
      path,
      JSON.stringify({ x: 8000, y: 8000, width: 100, height: 100 }),
    );
    expect(
      loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
    ).toEqual(DEFAULT_BOUNDS);
  });

  it("returns DEFAULT_BOUNDS when bounds are outside all screens @AC-4", () => {
    const path = userData();
    writeBoundsFile(
      path,
      JSON.stringify({
        x: 9000,
        y: 9000,
        width: MIN_WIDTH,
        height: MIN_HEIGHT,
      }),
    );
    expect(
      loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
    ).toEqual(DEFAULT_BOUNDS);
  });

  it("returns normalized bounds when on an injected display @AC-4", () => {
    const path = userData();
    writeBoundsFile(
      path,
      JSON.stringify({ x: 50.2, y: 60.8, width: 1000, height: 700 }),
    );
    expect(
      loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
    ).toEqual({
      x: 50,
      y: 61,
      width: 1000,
      height: 700,
    });
  });

  it("raises below-minimum sizes then accepts when still on screen @AC-4", () => {
    const path = userData();
    writeBoundsFile(
      path,
      JSON.stringify({ x: 10, y: 10, width: 100, height: 50 }),
    );
    expect(
      loadWindowBounds(path, { getDisplays: () => [primaryDisplay] }),
    ).toEqual({
      x: 10,
      y: 10,
      width: MIN_WIDTH,
      height: MIN_HEIGHT,
    });
  });
});

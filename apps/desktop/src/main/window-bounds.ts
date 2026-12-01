import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { screen } from "electron";

export interface WindowBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Minimal display shape needed for on-screen checks (injectable in tests). */
export interface DisplayWorkArea {
  workArea: {
    x: number;
    y: number;
    width: number;
    height: number;
  };
}

export interface LoadWindowBoundsOptions {
  getDisplays?: () => ReadonlyArray<DisplayWorkArea>;
}

export const DEFAULT_BOUNDS: WindowBounds = {
  x: 120,
  y: 80,
  width: 1280,
  height: 800,
};

export const MIN_WIDTH = 960;
export const MIN_HEIGHT = 600;

const STATE_FILE_NAME = "window-bounds.json";

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function parseBounds(raw: unknown): WindowBounds | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const record = raw as Record<string, unknown>;
  if (
    !isFiniteNumber(record.x) ||
    !isFiniteNumber(record.y) ||
    !isFiniteNumber(record.width) ||
    !isFiniteNumber(record.height)
  ) {
    return null;
  }
  return {
    x: record.x,
    y: record.y,
    width: record.width,
    height: record.height,
  };
}

function defaultDisplays(): ReadonlyArray<DisplayWorkArea> {
  return screen.getAllDisplays();
}

export function isBoundsOnScreen(
  bounds: WindowBounds,
  displays?: ReadonlyArray<DisplayWorkArea>,
): boolean {
  const list = displays ?? defaultDisplays();
  return list.some((display) => {
    const area = display.workArea;
    const centerX = bounds.x + bounds.width / 2;
    const centerY = bounds.y + bounds.height / 2;
    return (
      centerX >= area.x &&
      centerX <= area.x + area.width &&
      centerY >= area.y &&
      centerY <= area.y + area.height
    );
  });
}

export function normalizeBounds(bounds: WindowBounds): WindowBounds {
  return {
    x: Math.round(bounds.x),
    y: Math.round(bounds.y),
    width: Math.max(MIN_WIDTH, Math.round(bounds.width)),
    height: Math.max(MIN_HEIGHT, Math.round(bounds.height)),
  };
}

export function windowStatePath(userDataPath: string): string {
  return join(userDataPath, STATE_FILE_NAME);
}

export function loadWindowBounds(
  userDataPath: string,
  options?: LoadWindowBoundsOptions,
): WindowBounds {
  const filePath = windowStatePath(userDataPath);
  try {
    if (!existsSync(filePath)) {
      return { ...DEFAULT_BOUNDS };
    }
    const parsed: unknown = JSON.parse(readFileSync(filePath, "utf8"));
    const bounds = parseBounds(parsed);
    if (!bounds) {
      return { ...DEFAULT_BOUNDS };
    }
    const normalized = normalizeBounds(bounds);
    const displays = options?.getDisplays?.() ?? defaultDisplays();
    if (!isBoundsOnScreen(normalized, displays)) {
      return { ...DEFAULT_BOUNDS };
    }
    return normalized;
  } catch {
    return { ...DEFAULT_BOUNDS };
  }
}

export function saveWindowBounds(
  userDataPath: string,
  bounds: WindowBounds,
): void {
  const filePath = windowStatePath(userDataPath);
  try {
    mkdirSync(dirname(filePath), { recursive: true });
    writeFileSync(
      filePath,
      `${JSON.stringify(normalizeBounds(bounds), null, 2)}\n`,
      "utf8",
    );
  } catch {
    // Persistence must never crash the app.
  }
}

export interface ParsedShortcut {
  mod: boolean;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  key: string;
}

const MODIFIER_KEYS = new Set(["Control", "Meta", "Alt", "Shift"]);

const KEY_ALIASES: Record<string, string> = {
  "\\": "Backslash",
  backslash: "Backslash",
  "/": "Slash",
  slash: "Slash",
  ",": "Comma",
  comma: "Comma",
  ".": "Period",
  period: "Period",
  " ": "Space",
  space: "Space",
  enter: "Enter",
  escape: "Escape",
  esc: "Escape",
  tab: "Tab",
  backspace: "Backspace",
  arrowup: "ArrowUp",
  arrowdown: "ArrowDown",
  arrowleft: "ArrowLeft",
  arrowright: "ArrowRight",
};

const DISPLAY_KEYS: Record<string, string> = {
  Backslash: "\\",
  Slash: "/",
  Comma: ",",
  Period: ".",
  Space: "Space",
};

export function isMacPlatform(): boolean {
  if (typeof window !== "undefined") {
    const kernPlatform = window.kern?.platform;
    if (typeof kernPlatform === "string") {
      return kernPlatform === "darwin";
    }
  }
  if (typeof navigator !== "undefined") {
    const platform = navigator.platform ?? "";
    const ua = navigator.userAgent ?? "";
    return /Mac|iPhone|iPad|iPod/i.test(platform) || /Macintosh/i.test(ua);
  }
  return false;
}

function normalizeKeyToken(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const lower = trimmed.toLowerCase();
  if (lower in KEY_ALIASES) {
    return KEY_ALIASES[lower] ?? null;
  }
  if (/^[a-z0-9]$/i.test(trimmed)) {
    return trimmed.toUpperCase();
  }
  if (/^f([1-9]|1[0-2])$/i.test(trimmed)) {
    return trimmed.toUpperCase();
  }
  if (/^Key[A-Z]$/.test(trimmed)) {
    return trimmed.slice(3).toUpperCase();
  }
  if (/^Digit[0-9]$/.test(trimmed)) {
    return trimmed.slice(5);
  }
  return trimmed;
}

export function parseShortcut(raw: string): ParsedShortcut | null {
  const parts = raw
    .split("+")
    .map((part) => part.trim())
    .filter((part) => part.length > 0);

  if (parts.length === 0) {
    return null;
  }

  let mod = false;
  let ctrl = false;
  let alt = false;
  let shift = false;
  let key: string | null = null;

  for (const part of parts) {
    const lower = part.toLowerCase();
    if (lower === "mod" || lower === "cmdorctrl") {
      mod = true;
    } else if (lower === "ctrl" || lower === "control") {
      ctrl = true;
    } else if (lower === "alt" || lower === "option") {
      alt = true;
    } else if (lower === "shift") {
      shift = true;
    } else if (lower === "meta" || lower === "cmd" || lower === "command") {
      mod = true;
    } else {
      if (key !== null) {
        return null;
      }
      key = normalizeKeyToken(part);
    }
  }

  if (key === null) {
    return null;
  }

  return { mod, ctrl, alt, shift, key };
}

export function serializeShortcut(parsed: ParsedShortcut): string {
  const tokens: string[] = [];
  if (parsed.mod) tokens.push("Mod");
  if (parsed.ctrl) tokens.push("Ctrl");
  if (parsed.alt) tokens.push("Alt");
  if (parsed.shift) tokens.push("Shift");
  tokens.push(parsed.key);
  return tokens.join("+");
}

export function normalizeShortcut(raw: string): string | null {
  const parsed = parseShortcut(raw);
  return parsed === null ? null : serializeShortcut(parsed);
}

function normalizeEventKey(
  event: Pick<KeyboardEvent, "key" | "code">,
): string | null {
  if (MODIFIER_KEYS.has(event.key)) {
    return null;
  }
  if (event.code === "Backslash") {
    return "Backslash";
  }
  if (event.code === "Slash") {
    return "Slash";
  }
  if (event.code === "Comma") {
    return "Comma";
  }
  if (event.code === "Period") {
    return "Period";
  }
  if (/^Key[A-Z]$/.test(event.code)) {
    return event.code.slice(3);
  }
  if (/^Digit[0-9]$/.test(event.code)) {
    return event.code.slice(5);
  }
  return normalizeKeyToken(event.key);
}

export function matchesShortcut(
  event: Pick<
    KeyboardEvent,
    "key" | "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey"
  >,
  shortcut: string,
  mac: boolean = isMacPlatform(),
): boolean {
  const parsed = parseShortcut(shortcut);
  if (parsed === null) {
    return false;
  }

  const eventKey = normalizeEventKey(event);
  if (eventKey === null || eventKey !== parsed.key) {
    return false;
  }

  const expectedMeta = mac ? parsed.mod : false;
  const expectedCtrl = mac ? parsed.ctrl : parsed.mod || parsed.ctrl;

  return (
    event.metaKey === expectedMeta &&
    event.ctrlKey === expectedCtrl &&
    event.altKey === parsed.alt &&
    event.shiftKey === parsed.shift
  );
}

export function eventToShortcut(
  event: Pick<
    KeyboardEvent,
    "key" | "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey"
  >,
  mac: boolean = isMacPlatform(),
): string | null {
  const key = normalizeEventKey(event);
  if (key === null) {
    return null;
  }

  const mod = mac ? event.metaKey : event.ctrlKey;
  const ctrl = mac ? event.ctrlKey : false;
  const alt = event.altKey;
  const shift = event.shiftKey;

  if (!mod && !ctrl && !alt && !shift && !/^F([1-9]|1[0-2])$/.test(key)) {
    return null;
  }

  return serializeShortcut({ mod, ctrl, alt, shift, key });
}

export function formatShortcutForDisplay(
  shortcut: string,
  mac: boolean = isMacPlatform(),
): string {
  const parsed = parseShortcut(shortcut);
  if (parsed === null) {
    return shortcut;
  }
  const displayKey = DISPLAY_KEYS[parsed.key] ?? parsed.key;
  if (mac) {
    const parts: string[] = [];
    if (parsed.ctrl) parts.push("⌃");
    if (parsed.alt) parts.push("⌥");
    if (parsed.shift) parts.push("⇧");
    if (parsed.mod) parts.push("⌘");
    parts.push(displayKey);
    return parts.join("");
  }

  const parts: string[] = [];
  if (parsed.mod || parsed.ctrl) parts.push("Ctrl");
  if (parsed.alt) parts.push("Alt");
  if (parsed.shift) parts.push("Shift");
  parts.push(displayKey);
  return parts.join("+");
}

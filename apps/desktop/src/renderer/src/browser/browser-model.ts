import type { BrowserBounds, BrowserPick } from "../../../shared/kern-api";

export type DevicePreset = "desktop" | "tablet" | "phone";

export const DEVICE_SIZES: Record<
  DevicePreset,
  { width: number; height: number } | null
> = {
  desktop: null,
  tablet: { width: 768, height: 1024 },
  phone: { width: 390, height: 844 },
};

/**
 * Where the page goes inside the free area: all of it for the desktop, or the
 * size of the device (shrunk to fit) centered horizontally.
 */
export function deviceBounds(
  area: BrowserBounds,
  preset: DevicePreset,
): BrowserBounds {
  const size = DEVICE_SIZES[preset];
  if (size === null) {
    return area;
  }
  const scale = Math.min(1, area.width / size.width, area.height / size.height);
  const width = Math.floor(size.width * scale);
  const height = Math.floor(size.height * scale);
  return {
    x: area.x + Math.floor((area.width - width) / 2),
    y: area.y,
    width,
    height,
  };
}

function styleLines(styles: Readonly<Record<string, string>>): string {
  return Object.entries(styles)
    .filter(([, value]) => value.length > 0)
    .map(([name, value]) => `  ${name}: ${value}`)
    .join("\n");
}

/**
 * What the picker captured, as text for a change request or the reason of a
 * rejected criterion. The crop is shown in the app; the agent gets the rest.
 */
export function describePick(pick: BrowserPick, note: string): string {
  const parts = [
    note.trim(),
    `Element picked on ${pick.pageUrl}`,
    `Selector: ${pick.selector}`,
    `HTML:\n${pick.html}`,
    `Computed styles:\n${styleLines(pick.styles)}`,
  ].filter((part) => part.length > 0);
  return parts.join("\n\n");
}

/** Local address of a service by port. */
export function localServiceUrl(port: number): string {
  return `http://localhost:${port}`;
}

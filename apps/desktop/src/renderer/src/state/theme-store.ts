import { useEffect } from "react";
import { createPersistedStore, usePersistedStore } from "./persisted-store";

export type ThemePreference = "dark" | "light" | "system";
export type ResolvedTheme = "dark" | "light";

const DARK_MEDIA_QUERY = "(prefers-color-scheme: dark)";

function parseTheme(raw: unknown): ThemePreference | undefined {
  if (raw === "dark" || raw === "light" || raw === "system") {
    return raw;
  }
  return undefined;
}

export const themeStore = createPersistedStore<ThemePreference>(
  "kern.theme",
  parseTheme,
  "dark",
);

export function getSystemTheme(): ResolvedTheme {
  if (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function"
  ) {
    return window.matchMedia(DARK_MEDIA_QUERY).matches ? "dark" : "light";
  }
  return "dark";
}

export function resolveTheme(preference: ThemePreference): ResolvedTheme {
  if (preference === "system") {
    return getSystemTheme();
  }
  return preference;
}

export function applyThemeToDocument(
  preference?: ThemePreference,
): ResolvedTheme {
  const effective = resolveTheme(preference ?? themeStore.get());
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-theme", effective);
  }
  return effective;
}

export function setThemePreference(preference: ThemePreference): void {
  themeStore.set(preference);
  applyThemeToDocument(preference);
}

export function toggleTheme(): void {
  const current = resolveTheme(themeStore.get());
  setThemePreference(current === "dark" ? "light" : "dark");
}

export function useThemePreference(): ThemePreference {
  return usePersistedStore(themeStore);
}

export function useThemeSync(): ResolvedTheme {
  const preference = usePersistedStore(themeStore);
  const resolved = resolveTheme(preference);

  useEffect(() => {
    applyThemeToDocument(preference);
    if (
      preference !== "system" ||
      typeof window === "undefined" ||
      typeof window.matchMedia !== "function"
    ) {
      return;
    }
    const mql = window.matchMedia(DARK_MEDIA_QUERY);
    const onChange = (): void => {
      applyThemeToDocument("system");
    };
    mql.addEventListener("change", onChange);
    return () => {
      mql.removeEventListener("change", onChange);
    };
  }, [preference]);

  return resolved;
}

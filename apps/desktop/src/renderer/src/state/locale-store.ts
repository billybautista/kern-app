import { createPersistedStore, usePersistedStore } from "./persisted-store";

export type AppLocale = "es" | "en";

function parseLocale(raw: unknown): AppLocale | undefined {
  if (raw === "es" || raw === "en") {
    return raw;
  }
  return undefined;
}

export const localeStore = createPersistedStore<AppLocale>(
  "kern.locale",
  parseLocale,
  "es",
);

export function setLocale(locale: AppLocale): void {
  localeStore.set(locale);
}

export function useLocale(): AppLocale {
  return usePersistedStore(localeStore);
}

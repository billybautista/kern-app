import { createPersistedStore, usePersistedStore } from "./persisted-store";

function parseCompleted(raw: unknown): boolean | undefined {
  return typeof raw === "boolean" ? raw : undefined;
}

export const onboardingStore = createPersistedStore<boolean>(
  "kern.onboarding.completed",
  parseCompleted,
  false,
);

export function useOnboardingCompleted(): boolean {
  return usePersistedStore(onboardingStore);
}

export function setOnboardingCompleted(completed: boolean): void {
  onboardingStore.set(completed);
}

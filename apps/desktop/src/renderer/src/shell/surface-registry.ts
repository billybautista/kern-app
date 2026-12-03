import { type ReactNode, useSyncExternalStore } from "react";
import type { I18nKey } from "../i18n";

export interface SurfaceDefinition {
  id: string;
  titleKey: I18nKey;
  render: () => ReactNode;
}

const surfaceMap = new Map<string, SurfaceDefinition>();
const listeners = new Set<() => void>();
let snapshot: readonly SurfaceDefinition[] = [];

function emit(): void {
  snapshot = Array.from(surfaceMap.values());
  for (const listener of listeners) {
    listener();
  }
}

export function registerSurface(surface: SurfaceDefinition): () => void {
  surfaceMap.set(surface.id, surface);
  emit();
  return () => {
    if (surfaceMap.get(surface.id) === surface) {
      surfaceMap.delete(surface.id);
      emit();
    }
  };
}

export function useSurfaces(): readonly SurfaceDefinition[] {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    () => snapshot,
    () => snapshot,
  );
}

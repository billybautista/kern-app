import { useSyncExternalStore } from "react";

/** A text the composer should take as its draft (a suggestion the user picked). */
interface DraftSeed {
  text: string;
  id: number;
}

let seed: DraftSeed | null = null;
let counter = 0;
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useDraftSeed(): DraftSeed | null {
  return useSyncExternalStore(
    subscribe,
    () => seed,
    () => null,
  );
}

export function seedComposerDraft(text: string): void {
  counter += 1;
  seed = { text, id: counter };
  for (const listener of listeners) {
    listener();
  }
}

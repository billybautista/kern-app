import type { ModelChoice } from "../chat/model-choice";
import { createPersistedStore } from "./persisted-store";

function parseChoice(raw: unknown): ModelChoice | null | undefined {
  if (raw === null) {
    return null;
  }
  if (typeof raw !== "object" || !("provider" in raw)) {
    return undefined;
  }
  const { provider } = raw;
  const model = "model" in raw ? raw.model : null;
  const effort = "effort" in raw ? raw.effort : null;
  if (
    typeof provider !== "string" ||
    (model !== null && typeof model !== "string") ||
    (effort !== null && typeof effort !== "string")
  ) {
    return undefined;
  }
  return { provider, model, effort };
}

/** What the user last picked for a new thread. */
export const modelChoiceStore = createPersistedStore<ModelChoice | null>(
  "kern.modelChoice",
  parseChoice,
  null,
);

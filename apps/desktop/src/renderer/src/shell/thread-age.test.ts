import { describe, expect, it } from "vitest";
import type { I18nKey, TranslateVars } from "../i18n/i18n-keys";
import { messagesEs } from "../i18n/messages-es";
import { translate } from "../i18n/translate";
import { threadAgeLabel } from "./thread-age";

const NOW = Date.parse("2026-12-09T12:00:00Z");
const t = (key: I18nKey, vars?: TranslateVars) => translate(key, vars);
const ago = (ms: number) =>
  threadAgeLabel(new Date(NOW - ms).toISOString(), t, NOW);

describe("threadAgeLabel", () => {
  it("picks the largest whole unit", () => {
    expect(ago(10_000)).toBe(messagesEs["thread.age.now"]);
    expect(ago(5 * 60_000)).toBe("hace 5 min");
    expect(ago(3 * 3_600_000)).toBe("hace 3 h");
    expect(ago(2 * 86_400_000)).toBe("hace 2 d");
    expect(ago(65 * 86_400_000)).toBe("hace 2 m");
  });
});

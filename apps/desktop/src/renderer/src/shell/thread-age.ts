import type { I18nKey, TranslateVars } from "../i18n/i18n-keys";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** Short "how long ago" label for a session row; `now` is injectable for tests. */
export function threadAgeLabel(
  updatedAt: string,
  t: (key: I18nKey, vars?: TranslateVars) => string,
  now: number = Date.now(),
): string {
  const elapsed = Math.max(0, now - Date.parse(updatedAt));
  if (Number.isNaN(elapsed) || elapsed < MINUTE) return t("thread.age.now");
  if (elapsed < HOUR) {
    return t("thread.age.minutes", { count: Math.floor(elapsed / MINUTE) });
  }
  if (elapsed < DAY) {
    return t("thread.age.hours", { count: Math.floor(elapsed / HOUR) });
  }
  if (elapsed < 30 * DAY) {
    return t("thread.age.days", { count: Math.floor(elapsed / DAY) });
  }
  return t("thread.age.months", { count: Math.floor(elapsed / (30 * DAY)) });
}

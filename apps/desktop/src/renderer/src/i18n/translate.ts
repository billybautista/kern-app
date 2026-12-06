import type { I18nKey, Locale, TranslateVars } from "./i18n-keys";
import { messagesEn } from "./messages-en";
import { messagesEs } from "./messages-es";

const CATALOGS: Record<Locale, Record<I18nKey, string>> = {
  es: messagesEs,
  en: messagesEn,
};

export function translate(
  key: I18nKey,
  vars?: TranslateVars,
  locale: Locale = "es",
): string {
  const catalog = CATALOGS[locale];
  let text = catalog[key];
  if (vars !== undefined) {
    for (const [name, value] of Object.entries(vars)) {
      text = text.replaceAll(`{${name}}`, String(value));
    }
  }
  return text;
}

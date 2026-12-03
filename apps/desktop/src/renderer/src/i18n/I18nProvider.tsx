import { createContext, type ReactNode, useCallback, useContext } from "react";
import type { I18nKey, Locale, TranslateVars } from "./i18n-keys";
import { translate } from "./translate";

export type TranslateFn = (key: I18nKey, vars?: TranslateVars) => string;

export interface I18nContextValue {
  locale: Locale;
  t: TranslateFn;
}

const defaultValue: I18nContextValue = {
  locale: "es",
  t: (key, vars) => translate(key, vars, "es"),
};

const I18nContext = createContext<I18nContextValue>(defaultValue);

export interface I18nProviderProps {
  locale?: Locale | undefined;
  children: ReactNode;
}

export function I18nProvider({ locale = "es", children }: I18nProviderProps) {
  const t = useCallback<TranslateFn>(
    (key, vars) => translate(key, vars, locale),
    [locale],
  );

  return <I18nContext value={{ locale, t }}>{children}</I18nContext>;
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}

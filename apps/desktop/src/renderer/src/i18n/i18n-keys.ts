import type { messagesEs } from "./messages-es";

export type I18nKey = keyof typeof messagesEs;
export type Locale = "es";
export type TranslateVars = Record<string, string | number>;

import { es } from "./es";

export function t(key: keyof typeof es, vars?: Record<string, string>): string {
  let text: string = es[key];
  if (vars !== undefined) {
    for (const [name, value] of Object.entries(vars)) {
      text = text.replace(`{${name}}`, value);
    }
  }
  return text;
}

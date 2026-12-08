const MAX_TITLE_LENGTH = 80;

/** The first line with text, cut to a readable title. */
export function titleFromText(text: string): string {
  const line = text.split("\n").find((part) => part.trim().length > 0) ?? "";
  return line.trim().slice(0, MAX_TITLE_LENGTH).trim();
}

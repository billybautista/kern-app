/**
 * An agent that asks a question with a few clear answers ends the message with
 * a line `[[kern:options: first | second]]`. The line is for Kern: the reader
 * sees the question and one button per option.
 */
const OPTIONS_LINE = /^\[\[kern:options:(.*)\]\]$/;

export interface ReplyOptions {
  /** The message without the options line. */
  text: string;
  options: string[];
}

export function splitReplyOptions(text: string): ReplyOptions {
  const lines = text.trimEnd().split("\n");
  const last = lines.at(-1)?.trim() ?? "";
  const match = OPTIONS_LINE.exec(last);
  if (match === null) {
    return { text, options: [] };
  }
  const options = (match[1] ?? "")
    .split("|")
    .map((option) => option.trim())
    .filter((option) => option !== "");
  return {
    text: lines.slice(0, -1).join("\n").trimEnd(),
    options: options.slice(0, 4),
  };
}

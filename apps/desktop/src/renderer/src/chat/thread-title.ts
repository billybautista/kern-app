const MAX_TITLE_LENGTH = 60;

/**
 * How a request opens, before what it asks for. Dropping it leaves the subject:
 * "quiero sacar la seccion de docs" reads as "Sacar la seccion de docs".
 */
const PREAMBLES: readonly RegExp[] = [
  /^(hola|buenas|buen d[ií]a|hey|hi|hello)[,!.\s]+/i,
  /^(por favor|please)[,\s]+/i,
  /^(me gustar[ií]a|quisiera|quiero|necesito|quer[ií]a|necesitar[ií]a|podr[ií]as|puedes|pod[eé]s|can you|could you|i want to|i would like to|i need to|i want|i need)\s+(que\s+)?/i,
  /^(por favor|please)[,\s]+/i,
];

function capitalized(text: string): string {
  return text.charAt(0).toLocaleUpperCase() + text.slice(1);
}

/** Cuts at the last whole word that fits, so a title never ends mid-word. */
function cutAtWord(text: string, max: number): string {
  if (text.length <= max) {
    return text;
  }
  const cut = text.slice(0, max);
  const lastSpace = cut.lastIndexOf(" ");
  return (lastSpace > max / 2 ? cut.slice(0, lastSpace) : cut).trim();
}

/** The first line with text, as a short title: the subject of the request. */
export function titleFromText(text: string): string {
  const line = text.split("\n").find((part) => part.trim().length > 0) ?? "";
  let title = line.trim();
  for (const preamble of PREAMBLES) {
    const stripped = title.replace(preamble, "");
    // A request that is only the preamble keeps its own words.
    if (stripped.trim().length > 0) {
      title = stripped;
    }
  }
  title = title.replace(/[\s.,;:!?¿¡]+$/u, "").trim();
  return capitalized(cutAtWord(title, MAX_TITLE_LENGTH)).trim();
}

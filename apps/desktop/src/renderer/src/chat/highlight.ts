import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import go from "highlight.js/lib/languages/go";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import markdown from "highlight.js/lib/languages/markdown";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import typescript from "highlight.js/lib/languages/typescript";

hljs.registerLanguage("javascript", javascript);
hljs.registerLanguage("js", javascript);
hljs.registerLanguage("jsx", javascript);
hljs.registerLanguage("typescript", typescript);
hljs.registerLanguage("ts", typescript);
hljs.registerLanguage("tsx", typescript);
hljs.registerLanguage("python", python);
hljs.registerLanguage("py", python);
hljs.registerLanguage("rust", rust);
hljs.registerLanguage("rs", rust);
hljs.registerLanguage("bash", bash);
hljs.registerLanguage("sh", bash);
hljs.registerLanguage("shell", bash);
hljs.registerLanguage("json", json);
hljs.registerLanguage("markdown", markdown);
hljs.registerLanguage("md", markdown);
hljs.registerLanguage("go", go);

function escapeHtml(source: string): string {
  return source
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

const highlighted = new Map<string, string>();

export function highlightCode(source: string, language: string | null): string {
  const normalized = language?.trim().toLowerCase() ?? "";
  const cacheKey = `${normalized}\0${source}`;
  const cached = highlighted.get(cacheKey);
  if (cached !== undefined) {
    return cached;
  }
  const html =
    normalized.length > 0 && hljs.getLanguage(normalized) !== undefined
      ? hljs.highlight(source, {
          language: normalized,
          ignoreIllegals: true,
        }).value
      : escapeHtml(source);
  if (highlighted.size > 400) {
    highlighted.clear();
  }
  highlighted.set(cacheKey, html);
  return html;
}

export function languageFromClassName(
  className: string | undefined,
): string | null {
  if (className === undefined) {
    return null;
  }
  const match = /language-([\w+-]+)/.exec(className);
  return match?.[1] ?? null;
}

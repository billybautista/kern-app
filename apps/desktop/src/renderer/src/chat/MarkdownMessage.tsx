import type { ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import { useI18n } from "../i18n";
import { highlightCode, languageFromClassName } from "./highlight";

function safeHref(href: string | undefined): string | null {
  if (href === undefined || href.length === 0) {
    return null;
  }
  if (
    href.startsWith("/") ||
    href.startsWith("#") ||
    href.startsWith("./") ||
    href.startsWith("../")
  ) {
    return href;
  }
  try {
    const url = new URL(href);
    if (
      url.protocol === "http:" ||
      url.protocol === "https:" ||
      url.protocol === "mailto:"
    ) {
      return href;
    }
  } catch {
    return null;
  }
  return null;
}

function codeText(children: ReactNode): string {
  if (typeof children === "string") {
    return children.replace(/\n$/, "");
  }
  if (Array.isArray(children)) {
    return children
      .map((child) => (typeof child === "string" ? child : ""))
      .join("")
      .replace(/\n$/, "");
  }
  return "";
}

export function MarkdownMessage({ text }: { text: string }) {
  const { t } = useI18n();

  return (
    <div className="kern-markdown flex flex-col gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] leading-relaxed">
      <ReactMarkdown
        urlTransform={(url) => safeHref(url) ?? ""}
        components={{
          a: ({ href, children }) => {
            const safe = safeHref(href);
            if (safe === null) {
              return <span>{children}</span>;
            }
            return (
              <a href={safe} rel="noreferrer noopener" target="_blank">
                {children}
              </a>
            );
          },
          img: ({ alt }) => (
            <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("chat.markdown.remoteImageBlocked", { alt: alt ?? "" })}
            </span>
          ),
          code: ({ className, children }) => {
            const language = languageFromClassName(className);
            const source = codeText(children);
            if (language === null) {
              return <code className={className}>{source}</code>;
            }
            const html = highlightCode(source, language);
            return (
              <code
                className={`hljs ${className ?? ""}`.trim()}
                // highlight.js escapes the source before emitting token spans.
                // biome-ignore lint/security/noDangerouslySetInnerHtml: token markup from escaped source
                dangerouslySetInnerHTML={{ __html: html }}
              />
            );
          },
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}

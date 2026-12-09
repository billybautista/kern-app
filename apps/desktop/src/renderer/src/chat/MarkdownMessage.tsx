import { type ReactNode, useMemo } from "react";
import ReactMarkdown from "react-markdown";
import { useI18n } from "../i18n";
import { highlightCode, languageFromClassName } from "./highlight";

// Raw HTML, tables, strikethrough and reference links stay on the remark path.
const REMARK_REQUIRED =
  /<(?:[A-Za-z/!]|!--)|~~|\[[^\]]*\]\[[^\]]*\]|\n\|[^\n]*\|/;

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

type ImageLabel = (alt: string) => string;

interface CodeBlock {
  kind: "code";
  language: string;
  source: string;
}

interface HeadingBlock {
  kind: "heading";
  level: number;
  text: string;
}

interface ListBlock {
  kind: "list";
  ordered: boolean;
  items: string[];
}

interface QuoteBlock {
  kind: "quote";
  text: string;
}

interface ParagraphBlock {
  kind: "paragraph";
  text: string;
}

type Block = CodeBlock | HeadingBlock | ListBlock | QuoteBlock | ParagraphBlock;

function flowBlocks(source: string): Block[] {
  const blocks: Block[] = [];
  for (const chunk of source.split(/\n{2,}/)) {
    const trimmed = chunk.replace(/^\n+|\n+$/g, "");
    if (trimmed.length === 0) {
      continue;
    }
    const lines = trimmed.split("\n");
    const heading = /^(#{1,6})\s+(\S.*)$/.exec(lines[0] ?? "");
    if (
      lines.length === 1 &&
      heading?.[1] !== undefined &&
      heading[2] !== undefined
    ) {
      blocks.push({
        kind: "heading",
        level: heading[1].length,
        text: heading[2],
      });
      continue;
    }
    if (lines.every((line) => /^[-*]\s+\S/.test(line))) {
      blocks.push({
        kind: "list",
        ordered: false,
        items: lines.map((line) => line.replace(/^[-*]\s+/, "")),
      });
      continue;
    }
    if (lines.every((line) => /^\d+\.\s+\S/.test(line))) {
      blocks.push({
        kind: "list",
        ordered: true,
        items: lines.map((line) => line.replace(/^\d+\.\s+/, "")),
      });
      continue;
    }
    if (lines.every((line) => line.startsWith(">"))) {
      blocks.push({
        kind: "quote",
        text: lines.map((line) => line.replace(/^>\s?/, "")).join("\n"),
      });
      continue;
    }
    blocks.push({ kind: "paragraph", text: lines.join("\n") });
  }
  return blocks;
}

function splitBlocks(text: string): Block[] {
  const blocks: Block[] = [];
  const fence = /```([^\n`]*)\n([\s\S]*?)```/g;
  let cursor = 0;
  for (const match of text.matchAll(fence)) {
    const index = match.index ?? 0;
    if (index > cursor) {
      blocks.push(...flowBlocks(text.slice(cursor, index)));
    }
    blocks.push({
      kind: "code",
      language: (match[1] ?? "").trim(),
      source: (match[2] ?? "").replace(/\n$/, ""),
    });
    cursor = index + match[0].length;
  }
  if (cursor < text.length) {
    blocks.push(...flowBlocks(text.slice(cursor)));
  }
  return blocks;
}

function renderInline(source: string, imageLabel: ImageLabel): ReactNode[] {
  const nodes: ReactNode[] = [];
  let buffer = "";
  let key = 0;
  const flush = (): void => {
    if (buffer.length > 0) {
      nodes.push(buffer);
      buffer = "";
    }
  };

  let index = 0;
  while (index < source.length) {
    const marker = source.startsWith("**", index)
      ? "**"
      : source.startsWith("__", index)
        ? "__"
        : null;
    if (marker !== null) {
      const end = source.indexOf(marker, index + 2);
      if (end !== -1) {
        flush();
        nodes.push(
          <strong key={key}>
            {renderInline(source.slice(index + 2, end), imageLabel)}
          </strong>,
        );
        key += 1;
        index = end + 2;
        continue;
      }
    }
    if (source[index] === "`") {
      const end = source.indexOf("`", index + 1);
      if (end !== -1 && !source.slice(index + 1, end).includes("\n")) {
        flush();
        nodes.push(<code key={key}>{source.slice(index + 1, end)}</code>);
        key += 1;
        index = end + 1;
        continue;
      }
    }
    const image = source.startsWith("![", index);
    if (image || source[index] === "[") {
      const labelStart = image ? index + 2 : index + 1;
      const labelEnd = source.indexOf("]", labelStart);
      if (labelEnd !== -1 && source[labelEnd + 1] === "(") {
        const urlEnd = source.indexOf(")", labelEnd + 2);
        if (urlEnd !== -1) {
          const label = source.slice(labelStart, labelEnd);
          const url = source.slice(labelEnd + 2, urlEnd);
          flush();
          if (image) {
            nodes.push(<span key={key}>{imageLabel(label)}</span>);
          } else {
            const href = safeHref(url);
            nodes.push(
              href === null ? (
                <span key={key}>{label}</span>
              ) : (
                <a
                  key={key}
                  href={href}
                  rel="noreferrer noopener"
                  target="_blank"
                >
                  {renderInline(label, imageLabel)}
                </a>
              ),
            );
          }
          key += 1;
          index = urlEnd + 1;
          continue;
        }
      }
    }
    buffer += source[index] ?? "";
    index += 1;
  }
  flush();
  return nodes;
}

function renderBlock(
  block: Block,
  index: number,
  imageLabel: ImageLabel,
): ReactNode {
  if (block.kind === "code") {
    const html = highlightCode(
      block.source,
      block.language.length > 0 ? block.language : null,
    );
    const className =
      block.language.length > 0 ? `hljs language-${block.language}` : "hljs";
    return (
      <pre key={index}>
        <code
          className={className}
          // highlight.js escapes the source before emitting token spans.
          // biome-ignore lint/security/noDangerouslySetInnerHtml: token markup from escaped source
          dangerouslySetInnerHTML={{ __html: html }}
        />
      </pre>
    );
  }
  if (block.kind === "heading") {
    const content = renderInline(block.text, imageLabel);
    if (block.level === 1) {
      return <h1 key={index}>{content}</h1>;
    }
    if (block.level === 2) {
      return <h2 key={index}>{content}</h2>;
    }
    if (block.level === 3) {
      return <h3 key={index}>{content}</h3>;
    }
    if (block.level === 4) {
      return <h4 key={index}>{content}</h4>;
    }
    if (block.level === 5) {
      return <h5 key={index}>{content}</h5>;
    }
    return <h6 key={index}>{content}</h6>;
  }
  if (block.kind === "list") {
    const items = block.items.map((item) => (
      <li key={item}>{renderInline(item, imageLabel)}</li>
    ));
    return block.ordered ? (
      <ol key={index}>{items}</ol>
    ) : (
      <ul key={index}>{items}</ul>
    );
  }
  if (block.kind === "quote") {
    return (
      <blockquote key={index}>
        {renderInline(block.text, imageLabel)}
      </blockquote>
    );
  }
  return <p key={index}>{renderInline(block.text, imageLabel)}</p>;
}

function RemarkMessage({ text }: { text: string }) {
  const { t } = useI18n();
  return (
    <div className="kern-markdown font-[family-name:var(--kern-font-chat)] flex flex-col gap-[var(--kern-space-3)] text-[length:var(--kern-font-size-chat)] leading-[1.75]">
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

/** A line the agent writes for `kernd`, not for the reader. */
const KERN_MARKERS = /^[ \t]*\[\[kern:(?:tasks?|remember:[^\n]*?)\]\][ \t]*$/gm;

export function MarkdownMessage({ text: written }: { text: string }) {
  const text = written.replace(KERN_MARKERS, "").trimEnd();
  const { t } = useI18n();
  const imageLabel = useMemo<ImageLabel>(
    () => (alt) => t("chat.markdown.remoteImageBlocked", { alt }),
    [t],
  );
  if (REMARK_REQUIRED.test(text)) {
    return <RemarkMessage text={text} />;
  }
  return (
    <div className="kern-markdown font-[family-name:var(--kern-font-chat)] flex flex-col gap-[var(--kern-space-3)] text-[length:var(--kern-font-size-chat)] leading-[1.75]">
      {splitBlocks(text).map((block, index) =>
        renderBlock(block, index, imageLabel),
      )}
    </div>
  );
}

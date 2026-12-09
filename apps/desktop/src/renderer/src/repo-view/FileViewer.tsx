import type { FilesReadResult } from "protocol-ts";
import { useEffect, useMemo } from "react";
import { highlightCode } from "../chat/highlight";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import { useI18n } from "../i18n";

export function languageOfPath(path: string): string | null {
  const extension = path.split(".").pop()?.toLowerCase() ?? "";
  const known: Record<string, string> = {
    ts: "ts",
    tsx: "tsx",
    js: "js",
    jsx: "jsx",
    mjs: "js",
    cjs: "js",
    json: "json",
    md: "md",
    rs: "rs",
    py: "py",
    go: "go",
    sh: "sh",
    zsh: "sh",
  };
  return known[extension] ?? null;
}

function pdfUrl(base64: string): string {
  const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
  return URL.createObjectURL(new Blob([bytes], { type: "application/pdf" }));
}

function PdfFrame({ base64, title }: { base64: string; title: string }) {
  const url = useMemo(() => pdfUrl(base64), [base64]);
  useEffect(() => () => URL.revokeObjectURL(url), [url]);
  return (
    <iframe
      title={title}
      src={url}
      className="h-[70vh] w-full rounded-[var(--kern-radius-sm)] border-0"
    />
  );
}

/** Read-only view of one file: highlighted text, Markdown, an image or a PDF. */
export function FileViewer({ file }: { file: FilesReadResult }) {
  const { t } = useI18n();
  const html = useMemo(
    () =>
      file.kind === "text"
        ? highlightCode(file.content, languageOfPath(file.path))
        : "",
    [file],
  );
  switch (file.kind) {
    case "markdown":
      return <MarkdownMessage text={file.content} />;
    case "image":
      return (
        <img
          alt={file.path}
          src={`data:${file.mime ?? "image/png"};base64,${file.content}`}
          className="max-w-full rounded-[var(--kern-radius-sm)]"
        />
      );
    case "pdf":
      return <PdfFrame base64={file.content} title={file.path} />;
    case "unsupported":
      return (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("files.unsupported")}
        </p>
      );
    default:
      return (
        <pre className="overflow-auto rounded-[var(--kern-radius-sm)] bg-[var(--kern-color-bg-sunken)] p-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)]">
          <code
            data-testid="file-code"
            className="hljs"
            // highlight.js escapes the source before emitting token spans.
            // biome-ignore lint/security/noDangerouslySetInnerHtml: token markup from escaped source
            dangerouslySetInnerHTML={{ __html: html }}
          />
        </pre>
      );
  }
}

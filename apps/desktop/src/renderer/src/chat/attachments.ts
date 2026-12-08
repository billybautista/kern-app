export const PASTE_TEXT_LIMIT_BYTES = 32 * 1024;

const TEXT_EXTENSIONS = new Set([
  "txt",
  "md",
  "json",
  "ts",
  "tsx",
  "js",
  "jsx",
  "rs",
  "py",
  "go",
  "css",
  "html",
  "yml",
  "yaml",
  "toml",
  "sh",
]);

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "gif", "webp", "svg"]);

export type DraftAttachmentKind = "text" | "image" | "file";

export interface DraftAttachment {
  id: string;
  name: string;
  kind: DraftAttachmentKind;
  byteSize: number;
  binaryBlocked: boolean;
  text?: string;
}

export interface FeatureAttachmentDraft {
  kind: "image" | "link" | "file";
  name: string;
  location: string;
}

export function utf8ByteLength(text: string): number {
  return new TextEncoder().encode(text).length;
}

/** True when a paste is strictly larger than 32 KiB of UTF-8. */
export function isOversizedTextPaste(text: string): boolean {
  return utf8ByteLength(text) > PASTE_TEXT_LIMIT_BYTES;
}

export function hasBlockingAttachment(
  attachments: readonly DraftAttachment[],
): boolean {
  return attachments.some((attachment) => attachment.binaryBlocked);
}

export function composeChatText(
  draft: string,
  attachments: readonly DraftAttachment[],
): string {
  const blocks: string[] = [];
  const trimmed = draft.trim();
  if (trimmed.length > 0) {
    blocks.push(trimmed);
  }
  for (const attachment of attachments) {
    if (!attachment.binaryBlocked && attachment.text !== undefined) {
      blocks.push(`--- ${attachment.name} ---\n${attachment.text}`);
    }
  }
  return blocks.join("\n\n");
}

function extensionOf(name: string): string {
  const dot = name.lastIndexOf(".");
  if (dot < 0 || dot === name.length - 1) {
    return "";
  }
  return name.slice(dot + 1).toLowerCase();
}

async function readBlobText(file: Blob): Promise<string> {
  if (typeof file.text === "function") {
    return file.text();
  }
  return await new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.addEventListener("load", () => {
      resolve(typeof reader.result === "string" ? reader.result : "");
    });
    reader.addEventListener("error", () => {
      reject(reader.error ?? new Error("file read failed"));
    });
    reader.readAsText(file);
  });
}

export async function attachmentFromFile(
  file: File,
  id: string,
): Promise<DraftAttachment> {
  const extension = extensionOf(file.name);
  const isImage =
    file.type.startsWith("image/") || IMAGE_EXTENSIONS.has(extension);
  if (isImage) {
    return {
      id,
      name: file.name,
      kind: "image",
      byteSize: file.size,
      binaryBlocked: true,
    };
  }

  const isText =
    file.type.startsWith("text/") ||
    file.type === "application/json" ||
    file.type === "application/javascript" ||
    TEXT_EXTENSIONS.has(extension);
  if (isText) {
    const text = await readBlobText(file);
    return {
      id,
      name: file.name,
      kind: "text",
      byteSize: utf8ByteLength(text),
      binaryBlocked: false,
      text,
    };
  }

  return {
    id,
    name: file.name,
    kind: "file",
    byteSize: file.size,
    binaryBlocked: true,
  };
}

export function filesFromList(list: FileList | readonly File[]): File[] {
  return Array.from(list);
}

function isAdmittedUrl(value: string): boolean {
  return /^https?:\/\/\S+$/i.test(value);
}

/**
 * Attachments of a new task. Pasted or selected text travels in `location`.
 * Binary files are omitted.
 */
export function toFeatureAttachments(
  attachments: readonly DraftAttachment[],
): FeatureAttachmentDraft[] {
  const mapped: FeatureAttachmentDraft[] = [];
  for (const attachment of attachments) {
    if (attachment.binaryBlocked) {
      continue;
    }
    if (attachment.text !== undefined) {
      mapped.push({
        kind: "file",
        name: attachment.name,
        location: attachment.text,
      });
    }
  }
  return mapped;
}

/** The `@path` and `@https://…` mentions of a text, once each. */
export function mentionedReferences(text: string): FeatureAttachmentDraft[] {
  const found = new Map<string, FeatureAttachmentDraft>();
  for (const match of text.matchAll(/(?:^|\s)@(\S+)/g)) {
    const reference = (match[1] ?? "").replace(/[.,;:)\]]+$/, "");
    const link = isAdmittedUrl(reference);
    // "@ana" is a person, not a file.
    const path =
      /[./]/.test(reference) &&
      !/^[/~]/.test(reference) &&
      !/:\/\/|\\/.test(reference);
    if (link || path) {
      found.set(reference, {
        kind: link ? "link" : "file",
        name: reference,
        location: reference,
      });
    }
  }
  return [...found.values()];
}

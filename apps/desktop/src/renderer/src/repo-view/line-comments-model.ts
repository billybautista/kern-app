import type { DiffFileInfo } from "protocol-ts";

export interface LineComment {
  id: string;
  repoId: string;
  path: string;
  /** Line of the new version of the file, starting at 1. */
  line: number;
  text: string;
}

export interface ChangeRequestDraft {
  repoId: string;
  description: string;
}

/**
 * One change request per repo, so each goes to the Developer of that repo.
 * The text is for the agent, so it is in English like the prompts.
 */
export function buildChangeRequests(
  comments: readonly LineComment[],
  repoNames: Readonly<Record<string, string>>,
  quote: (repoId: string, path: string, line: number) => string | null,
): ChangeRequestDraft[] {
  const byRepo = new Map<string, LineComment[]>();
  for (const comment of comments) {
    byRepo.set(comment.repoId, [
      ...(byRepo.get(comment.repoId) ?? []),
      comment,
    ]);
  }
  return [...byRepo.entries()].map(([repoId, repoComments]) => {
    const lines = repoComments
      .slice()
      .sort((a, b) => a.path.localeCompare(b.path) || a.line - b.line)
      .map((comment) => {
        const code = quote(repoId, comment.path, comment.line);
        const quoted = code === null ? "" : `\n  > ${code}`;
        return `- ${comment.path}:${comment.line}${quoted}\n  ${comment.text.trim()}`;
      });
    const name = repoNames[repoId] ?? repoId;
    return {
      repoId,
      description: `Review comments on the diff of ${name}:\n\n${lines.join("\n")}`,
    };
  });
}

/** Text of one line of the new side of a file, or null when it does not exist. */
export function lineOfFile(file: DiffFileInfo, line: number): string | null {
  const text = file.modified.split("\n")[line - 1];
  return text === undefined ? null : text.trim().slice(0, 200);
}

export function filterDiffFiles(
  files: readonly DiffFileInfo[],
  query: string,
): DiffFileInfo[] {
  const needle = query.trim().toLowerCase();
  if (needle.length === 0) {
    return [...files];
  }
  return files.filter(
    (file) =>
      file.path.toLowerCase().includes(needle) ||
      file.modified.toLowerCase().includes(needle) ||
      file.original.toLowerCase().includes(needle),
  );
}

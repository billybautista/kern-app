import { isAbsolute, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ALLOWED_EXTERNAL_PROTOCOLS = new Set(["http:", "https:", "mailto:"]);

/**
 * True only for http:, https:, and mailto: after URL parsing.
 * Invalid URLs and every other protocol are rejected.
 */
export function isAllowedExternalUrl(url: string): boolean {
  try {
    const parsed = new URL(url);
    return ALLOWED_EXTERNAL_PROTOCOLS.has(parsed.protocol);
  } catch {
    return false;
  }
}

/**
 * Filesystem containment check using resolved paths, never raw URL prefixes.
 * Equal paths and descendants of root are allowed; `..` escapes are not.
 *
 * Symlink escapes are a residual risk without realpath (no extra deps).
 */
export function isPathInsideRoot(
  candidatePath: string,
  rootDir: string,
): boolean {
  const resolvedRoot = resolve(rootDir);
  const resolvedCandidate = resolve(candidatePath);
  const rel = relative(resolvedRoot, resolvedCandidate);
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
}

export interface RendererNavigationOptions {
  allowedFileRoot: string;
  rendererDevUrl?: string | null;
}

/**
 * Whether the renderer may navigate in-app to `url`.
 * - file: only under allowedFileRoot (normalized path containment)
 * - http(s): same-origin with rendererDevUrl; userinfo always rejected
 * - other protocols: never
 */
export function isAllowedRendererNavigation(
  url: string,
  options: RendererNavigationOptions,
): boolean {
  let candidate: URL;
  try {
    candidate = new URL(url);
  } catch {
    return false;
  }

  if (candidate.protocol === "file:") {
    let filePath: string;
    try {
      filePath = fileURLToPath(candidate);
    } catch {
      return false;
    }
    return isPathInsideRoot(filePath, options.allowedFileRoot);
  }

  if (candidate.protocol === "http:" || candidate.protocol === "https:") {
    if (candidate.username !== "" || candidate.password !== "") {
      return false;
    }

    const rendererDevUrl = options.rendererDevUrl;
    if (
      rendererDevUrl === undefined ||
      rendererDevUrl === null ||
      rendererDevUrl.length === 0
    ) {
      return false;
    }

    let allowed: URL;
    try {
      allowed = new URL(rendererDevUrl);
    } catch {
      return false;
    }

    return candidate.origin === allowed.origin;
  }

  return false;
}

import { createHash } from "node:crypto";
import {
  createReadStream,
  existsSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";

/**
 * Filenames electron-updater 6.8.x requests on macOS.
 * Stable channel: `latest-mac.yml`.
 * Beta channel: `beta-mac.yml`, then `latest-mac.yml` if that file 404s.
 * The GitHub provider fixture in the desktop tests locks these names.
 */
export const MAC_STABLE_MANIFEST = "latest-mac.yml";
export const MAC_BETA_MANIFEST = "beta-mac.yml";

export function requiredMacManifests(): readonly string[] {
  return [MAC_STABLE_MANIFEST, MAC_BETA_MANIFEST];
}

export type UpdateFileRef = {
  url: string;
  sha512: string;
  size: number;
};

export type MacUpdateManifest = {
  version: string;
  files: UpdateFileRef[];
};

function unquote(value: string): string {
  if (
    (value.startsWith('"') && value.endsWith('"')) ||
    (value.startsWith("'") && value.endsWith("'"))
  ) {
    return value.slice(1, -1);
  }
  return value;
}

function isTopLevel(line: string): boolean {
  return line.length > 0 && !line.startsWith(" ") && !line.startsWith("\t");
}

/**
 * Parses the macOS update manifest electron-builder writes.
 * Only the fields the updater checks are required: version, url, sha512, size.
 */
export function parseMacUpdateManifest(raw: string): MacUpdateManifest {
  let version = "";
  const files: UpdateFileRef[] = [];
  let current: { url?: string; sha512?: string; size?: number } | null = null;
  let inFiles = false;

  const flush = (): void => {
    if (current === null) {
      return;
    }
    const { url, sha512, size } = current;
    current = null;
    if (url === undefined || sha512 === undefined || size === undefined) {
      throw new Error("Update manifest entry is missing url, sha512, or size");
    }
    if (!Number.isInteger(size) || size < 0) {
      throw new Error(`Update manifest size is not a byte count: ${url}`);
    }
    files.push({ url, sha512, size });
  };

  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed.length === 0 || trimmed.startsWith("#")) {
      continue;
    }
    if (isTopLevel(line) && trimmed !== "files:" && inFiles) {
      flush();
      inFiles = false;
    }
    if (trimmed === "files:") {
      inFiles = true;
      continue;
    }
    if (!inFiles && trimmed.startsWith("version:")) {
      version = unquote(trimmed.slice("version:".length).trim());
      continue;
    }
    if (
      inFiles &&
      (trimmed.startsWith("- url:") || trimmed.startsWith("-url:"))
    ) {
      flush();
      const rawUrl = trimmed.startsWith("- url:")
        ? trimmed.slice("- url:".length)
        : trimmed.slice("-url:".length);
      current = { url: unquote(rawUrl.trim()) };
      continue;
    }
    if (!inFiles || current === null) {
      continue;
    }
    if (trimmed.startsWith("sha512:")) {
      current.sha512 = unquote(trimmed.slice("sha512:".length).trim());
      continue;
    }
    if (trimmed.startsWith("size:")) {
      current.size = Number(trimmed.slice("size:".length).trim());
    }
  }
  flush();

  if (version.length === 0) {
    throw new Error("Update manifest is missing version");
  }
  if (files.length === 0) {
    throw new Error("Update manifest lists no files");
  }
  return { version, files };
}

function hashAndSize(path: string): Promise<{ sha512: string; size: number }> {
  return new Promise((resolve, reject) => {
    const hash = createHash("sha512");
    let size = 0;
    const stream = createReadStream(path);
    stream.on("error", reject);
    stream.on("data", (chunk: Buffer | string) => {
      const bytes = typeof chunk === "string" ? Buffer.from(chunk) : chunk;
      size += bytes.length;
      hash.update(bytes);
    });
    stream.on("end", () => {
      resolve({ sha512: hash.digest("base64"), size });
    });
  });
}

export async function verifyMacUpdateManifestFile(
  distDir: string,
  manifestName: string,
  expectedVersion: string,
): Promise<void> {
  const manifestPath = join(distDir, manifestName);
  if (!existsSync(manifestPath)) {
    throw new Error(`Missing update manifest ${manifestName}`);
  }
  const manifest = parseMacUpdateManifest(readFileSync(manifestPath, "utf8"));
  if (manifest.version !== expectedVersion) {
    throw new Error(
      `${manifestName} version is ${manifest.version}, expected ${expectedVersion}`,
    );
  }
  for (const file of manifest.files) {
    if (file.url.includes("..") || file.url.startsWith("/")) {
      throw new Error(`Update manifest path is not a dist file: ${file.url}`);
    }
    const filePath = join(distDir, file.url);
    if (!existsSync(filePath)) {
      throw new Error(`${manifestName} references missing file ${file.url}`);
    }
    const actual = await hashAndSize(filePath);
    if (actual.size !== file.size) {
      throw new Error(
        `${file.url} size is ${actual.size}, manifest says ${file.size}`,
      );
    }
    if (actual.sha512 !== file.sha512) {
      throw new Error(`${file.url} sha512 does not match ${manifestName}`);
    }
  }
}

/**
 * electron-builder writes one manifest (`latest-mac.yml` or `beta-mac.yml`).
 * Publish both names with the same bytes: stable clients request
 * `latest-mac.yml`, and a beta client requests `beta-mac.yml` before falling
 * back to `latest-mac.yml`.
 */
export function ensureChannelManifests(distDir: string): string[] {
  const required = requiredMacManifests();
  const present = required.filter((name) => existsSync(join(distDir, name)));
  if (present.length === 0) {
    throw new Error(
      "electron-builder did not write latest-mac.yml or beta-mac.yml",
    );
  }
  const sourceName = present[0];
  if (sourceName === undefined) {
    throw new Error("electron-builder did not write a macOS update manifest");
  }
  const source = readFileSync(join(distDir, sourceName));
  for (const name of present) {
    const bytes = readFileSync(join(distDir, name));
    if (!bytes.equals(source)) {
      throw new Error(`Update manifests disagree: ${name} and ${sourceName}`);
    }
  }
  for (const name of required) {
    const dest = join(distDir, name);
    if (!existsSync(dest)) {
      writeFileSync(dest, source);
    }
  }
  return [...required];
}

const APP_UPDATE_KEYS = new Set([
  "provider",
  "owner",
  "repo",
  "updaterCacheDirName",
  "releaseType",
]);

export function assertPublicUpdateConfig(
  raw: string,
  expected: { owner: string; repo: string },
): void {
  const values = new Map<string, string>();
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed.length === 0 || trimmed.startsWith("#")) {
      continue;
    }
    const separator = trimmed.indexOf(":");
    if (separator <= 0) {
      throw new Error("app-update.yml has a line that is not a public field");
    }
    const key = trimmed.slice(0, separator).trim();
    if (!APP_UPDATE_KEYS.has(key)) {
      throw new Error(`app-update.yml has unexpected field ${key}`);
    }
    values.set(key, unquote(trimmed.slice(separator + 1).trim()));
  }
  if (values.get("provider") !== "github") {
    throw new Error("app-update.yml provider is not github");
  }
  if (
    values.get("owner") !== expected.owner ||
    values.get("repo") !== expected.repo
  ) {
    throw new Error("app-update.yml owner or repo does not match the release");
  }
}

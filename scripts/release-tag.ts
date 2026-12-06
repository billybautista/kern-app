import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** `vX.Y.Z` or `vX.Y.Z-beta.N`. Numeric pieces cannot have leading zeros. */
const RELEASE_TAG =
  /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-beta\.(0|[1-9]\d*))?$/;

const REPOSITORY = /^([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)$/;

export type ReleaseChannel = "stable" | "beta";

export type ReleaseIdentity = {
  tag: string;
  /** SemVer without the leading `v`. Used by Electron and the macOS manifest. */
  version: string;
  channel: ReleaseChannel;
  prerelease: boolean;
  owner: string;
  repo: string;
};

export function parseReleaseTag(tag: string): {
  tag: string;
  version: string;
  channel: ReleaseChannel;
  prerelease: boolean;
} {
  if (!RELEASE_TAG.test(tag)) {
    throw new Error(
      `Invalid release tag "${tag}". Expected vX.Y.Z or vX.Y.Z-beta.N`,
    );
  }
  const prerelease = tag.includes("-beta.");
  return {
    tag,
    version: tag.slice(1),
    channel: prerelease ? "beta" : "stable",
    prerelease,
  };
}

export function parseRepository(repository: string): {
  owner: string;
  repo: string;
} {
  const match = REPOSITORY.exec(repository);
  const owner = match?.[1];
  const repo = match?.[2];
  if (owner === undefined || repo === undefined) {
    throw new Error(`Invalid repository "${repository}". Expected owner/name`);
  }
  return { owner, repo };
}

export function parseReleaseIdentity(
  tag: string,
  repository: string,
): ReleaseIdentity {
  return { ...parseReleaseTag(tag), ...parseRepository(repository) };
}

function main(): void {
  const argv = process.argv.slice(2);
  if (argv[0] !== "--check" || argv[1] === undefined || argv[2] === undefined) {
    process.stderr.write(
      "Usage: node scripts/release-tag.ts --check <tag> <owner/name>\n",
    );
    process.exit(1);
  }
  try {
    const identity = parseReleaseIdentity(argv[1], argv[2]);
    process.stdout.write(`${JSON.stringify(identity)}\n`);
  } catch (error) {
    const message = error instanceof Error ? error.message : "Invalid release";
    process.stderr.write(`${message}\n`);
    process.exit(1);
  }
}

const invokedScript = process.argv[1];
const isMain =
  invokedScript !== undefined &&
  resolve(invokedScript) === fileURLToPath(import.meta.url);
if (isMain) {
  main();
}

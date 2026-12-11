// Frees disk used by the git worktrees of this repository. Preview by default.
//
//   pnpm reclaim-space                 list what could go, change nothing
//   pnpm reclaim-space --apply         delete it
//   pnpm reclaim-space --days=3        idle threshold for build folders (default 7)
//
// What it touches, and nothing else:
//   - `target/` and `node_modules/` of a worktree nobody used for N days
//   - whole worktrees whose branch is merged into origin/main and that have
//     no uncommitted changes (the branch itself stays)
// The main checkout and the worktree you run it from are never touched.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, rmSync, statSync } from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");
const DAY_MS = 24 * 60 * 60 * 1000;
const GIB = 1024 ** 3;
const BUILD_DIRS = ["target", "node_modules"];

const args = process.argv.slice(2);
const apply = args.includes("--apply");
const days = Number(
  args.find((arg) => arg.startsWith("--days="))?.slice("--days=".length) ?? 7,
);

function git(cwd: string, ...rest: string[]): string {
  return execFileSync("git", rest, {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  }).trim();
}

function sizeOf(dir: string): number {
  let total = 0;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    try {
      if (entry.isSymbolicLink()) {
        continue;
      }
      total += entry.isDirectory() ? sizeOf(full) : statSync(full).size;
    } catch {
      // A file that vanished while counting does not matter.
    }
  }
  return total;
}

function gib(bytes: number): string {
  return `${(bytes / GIB).toFixed(1)} GB`;
}

type Worktree = { dir: string; branch: string | null };

function worktrees(): Worktree[] {
  const found: Worktree[] = [];
  let current: Partial<Worktree> = {};
  for (const line of git(ROOT, "worktree", "list", "--porcelain").split("\n")) {
    if (line.startsWith("worktree ")) {
      current = { dir: line.slice("worktree ".length), branch: null };
    } else if (line.startsWith("branch ")) {
      current.branch = line.slice("branch refs/heads/".length);
    } else if (line === "" && current.dir !== undefined) {
      found.push(current as Worktree);
      current = {};
    }
  }
  return found;
}

const [main, ...others] = worktrees();
const here = ROOT;
let freed = 0;

try {
  git(ROOT, "fetch", "--quiet", "origin", "main");
} catch {
  console.log(
    "note: could not reach origin; merged worktrees use the last fetch",
  );
}

for (const worktree of others) {
  if (worktree.dir === here || !existsSync(worktree.dir)) {
    continue;
  }
  const dirty = git(worktree.dir, "status", "--porcelain")
    .split("\n")
    .filter(
      (line) => line !== "" && !BUILD_DIRS.some((dir) => line.includes(dir)),
    ).length;
  const merged =
    worktree.branch !== null &&
    git(ROOT, "branch", "-r", "--merged", "origin/main")
      .split("\n")
      .some((name) => name.trim() === `origin/${worktree.branch}`);
  const label = `${path.basename(worktree.dir)} (${worktree.branch ?? "detached"})`;

  if (merged && dirty === 0) {
    const size = sizeOf(worktree.dir);
    freed += size;
    console.log(`remove worktree  ${label}  ${gib(size)}  merged, clean`);
    if (apply) {
      git(ROOT, "worktree", "remove", "--force", worktree.dir);
    }
    continue;
  }
  for (const name of BUILD_DIRS) {
    const dir = path.join(worktree.dir, name);
    if (!existsSync(dir)) {
      continue;
    }
    const idleDays = (Date.now() - statSync(dir).mtimeMs) / DAY_MS;
    if (idleDays < days) {
      continue;
    }
    const size = sizeOf(dir);
    freed += size;
    console.log(
      `remove ${name.padEnd(12)} ${label}  ${gib(size)}  idle ${idleDays.toFixed(0)} days`,
    );
    if (apply) {
      rmSync(dir, { recursive: true, force: true });
    }
  }
}

console.log(
  freed === 0
    ? `Nothing to free (main checkout: ${main?.dir}).`
    : `${apply ? "Freed" : "Would free"} ${gib(freed)}.${apply ? "" : " Run with --apply to do it."}`,
);

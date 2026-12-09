// Pre-handoff gate: runs only the checks the changed files need, at low priority and
// within a CPU budget. CI (scripts/check.sh) still runs the full suite.
//
//   pnpm check:changed                  compare against the merge base with origin/main
//   pnpm check:changed --base=<ref>     compare against another ref
//   pnpm check:changed --dry-run        print the plan and run nothing
//   pnpm check:changed --force          ignore the cached pass
//
// Uncommitted and untracked files count. A rerun on the same files and the same
// base prints the cached pass instead of running again.
import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  readdirSync,
  readFileSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");
const OUTPUT_TAIL_LINES = 200;
const STEP_TIMEOUT_MS = 30 * 60_000;
const NICE = 10;
const GIB = 1024 ** 3;

type Step = { name: string; lane: "rust" | "ts"; cmd: string; args: string[] };
type RustPackage = { name: string; dir: string; deps: string[] };
type NodePackage = {
  name: string;
  dir: string;
  deps: string[];
  scripts: Set<string>;
};

const argv = process.argv.slice(2).filter((arg) => arg !== "--");
const flag = (name: string) => argv.includes(`--${name}`);
const option = (name: string) =>
  argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);

function git(...args: string[]): string {
  return execFileSync("git", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  }).trim();
}

function tryGit(...args: string[]): string | null {
  try {
    return git(...args);
  } catch {
    return null;
  }
}

function resolveBase(): string {
  const requested = option("base");
  if (requested) return git("rev-parse", requested);
  for (const ref of ["origin/main", "main"]) {
    const base = tryGit("merge-base", "HEAD", ref);
    if (base) return base;
  }
  return git("rev-parse", "HEAD");
}

function changedFiles(base: string): string[] {
  const forced = option("files");
  if (forced) return forced.split(",").filter(Boolean);
  const lines = (output: string) => output.split("\n").filter(Boolean);
  return [
    ...new Set([
      ...lines(git("diff", "--name-only", base)),
      ...lines(git("ls-files", "--others", "--exclude-standard")),
    ]),
  ].sort();
}

function rustPackages(): RustPackage[] {
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--no-deps", "--format-version", "1", "--offline"],
      {
        cwd: ROOT,
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
      },
    ),
  ) as {
    packages: {
      name: string;
      manifest_path: string;
      dependencies: { name: string }[];
    }[];
  };
  const names = new Set(metadata.packages.map((pkg) => pkg.name));
  return metadata.packages.map((pkg) => ({
    name: pkg.name,
    dir: path.relative(ROOT, path.dirname(pkg.manifest_path)),
    deps: pkg.dependencies
      .map((dep) => dep.name)
      .filter((dep) => names.has(dep)),
  }));
}

function nodePackages(): NodePackage[] {
  const found: NodePackage[] = [];
  for (const parent of ["apps", "packages"]) {
    for (const entry of readdirSync(path.join(ROOT, parent), {
      withFileTypes: true,
    })) {
      const manifest = path.join(ROOT, parent, entry.name, "package.json");
      if (!entry.isDirectory() || !existsSync(manifest)) continue;
      const json = JSON.parse(readFileSync(manifest, "utf8")) as {
        name: string;
        scripts?: Record<string, string>;
        dependencies?: Record<string, string>;
        devDependencies?: Record<string, string>;
      };
      const deps = Object.entries({
        ...json.dependencies,
        ...json.devDependencies,
      })
        .filter(([, version]) => String(version).startsWith("workspace:"))
        .map(([name]) => name);
      found.push({
        name: json.name,
        dir: `${parent}/${entry.name}`,
        deps,
        scripts: new Set(Object.keys(json.scripts ?? {})),
      });
    }
  }
  return found;
}

/** The named packages plus everything that depends on them, directly or not. */
function withDependents<T extends { name: string; deps: string[] }>(
  all: T[],
  start: Set<string>,
) {
  const hit = new Set(start);
  for (let grew = true; grew; ) {
    grew = false;
    for (const pkg of all) {
      if (!hit.has(pkg.name) && pkg.deps.some((dep) => hit.has(dep))) {
        hit.add(pkg.name);
        grew = true;
      }
    }
  }
  return all.filter((pkg) => hit.has(pkg.name));
}

const WORKSPACE_WIDE_RUST =
  /^(Cargo\.(toml|lock)|rust-toolchain\.toml|rustfmt\.toml|\.cargo\/)/;
const WORKSPACE_WIDE_NODE =
  /^(package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|tsconfig\.base\.json|biome\.json)$/;
const TEMPLATE_INPUTS = /^(prompts|templates)\//;
const CHECKABLE = /\.(ts|tsx|js|jsx|mjs|cjs|mts|cts|json|jsonc)$/;

function cargoBudget(cores: number): number {
  return Math.max(1, Math.floor(cores / 2));
}

function planSteps(files: string[]): { steps: Step[]; notes: string[] } {
  const steps: Step[] = [];
  const notes: string[] = [];
  const cores = os.availableParallelism();

  const rust = rustPackages();
  const rustWide = files.some((file) => WORKSPACE_WIDE_RUST.test(file));
  const touchedCrates = new Set(
    rust
      .filter((pkg) => files.some((file) => file.startsWith(`${pkg.dir}/`)))
      .map((pkg) => pkg.name),
  );
  if (files.some((file) => TEMPLATE_INPUTS.test(file)))
    touchedCrates.add("engine");
  const affectedCrates = rustWide ? rust : withDependents(rust, touchedCrates);
  if (affectedCrates.length > 0) {
    const packageArgs = affectedCrates.flatMap((pkg) => ["-p", pkg.name]);
    steps.push({
      name: "cargo fmt",
      lane: "rust",
      cmd: "cargo",
      args: ["fmt", "--all", "--check"],
    });
    steps.push({
      name: `cargo clippy (${affectedCrates.map((pkg) => pkg.name).join(", ")})`,
      lane: "rust",
      cmd: "cargo",
      args: ["clippy", ...packageArgs, "--all-targets", "--", "-D", "warnings"],
    });
    steps.push({
      name: "cargo test",
      lane: "rust",
      cmd: "cargo",
      args: [
        "test",
        ...packageArgs,
        "--",
        `--test-threads=${cargoBudget(cores)}`,
      ],
    });
  }
  if (files.some((file) => file.startsWith("crates/protocol/"))) {
    notes.push(
      "crates/protocol changed: CI also checks the generated types (pnpm gen:protocol).",
    );
  }

  const nodes = nodePackages();
  const nodeWide = files.some((file) => WORKSPACE_WIDE_NODE.test(file));
  const touchedNodes = new Set(
    nodes
      .filter((pkg) => files.some((file) => file.startsWith(`${pkg.dir}/`)))
      .map((pkg) => pkg.name),
  );
  const affectedNodes = nodeWide ? nodes : withDependents(nodes, touchedNodes);

  const existing = files.filter((file) => existsSync(path.join(ROOT, file)));
  const checkable = existing.filter((file) => CHECKABLE.test(file));
  if (checkable.length > 0) {
    steps.push({
      name: "biome check",
      lane: "ts",
      cmd: "pnpm",
      args: [
        "exec",
        "biome",
        "check",
        "--no-errors-on-unmatched",
        ...checkable,
      ],
    });
  }
  for (const pkg of affectedNodes.filter((candidate) =>
    candidate.scripts.has("typecheck"),
  )) {
    steps.push({
      name: `typecheck ${pkg.name}`,
      lane: "ts",
      cmd: "pnpm",
      args: ["--filter", pkg.name, "typecheck"],
    });
  }
  for (const pkg of nodes.filter(
    (candidate) =>
      touchedNodes.has(candidate.name) && candidate.scripts.has("test"),
  )) {
    const inPackage = existing
      .filter((file) => file.startsWith(`${pkg.dir}/`))
      .map((file) => path.relative(pkg.dir, file))
      .filter((file) => /\.[cm]?[jt]sx?$/.test(file));
    if (inPackage.length === 0) continue;
    steps.push({
      name: `vitest related ${pkg.name}`,
      lane: "ts",
      cmd: "pnpm",
      args: [
        "--filter",
        pkg.name,
        "exec",
        "vitest",
        "related",
        "--run",
        "--passWithNoTests",
        "--maxWorkers=2",
        ...inPackage,
      ],
    });
  }

  const rendererTouched = files.some(
    (file) =>
      file.startsWith("apps/desktop/src/renderer/") ||
      file.startsWith("packages/ui/"),
  );
  if (rendererTouched) {
    notes.push(
      "UI changed: Playwright (tests/playwright) is not run here. Start `pnpm dev:web` and run it when the change needs a browser.",
    );
  }
  if (files.some((file) => /^tests\/[^/]+\.test\.ts$/.test(file))) {
    notes.push(
      "Acceptance tests (tests/*.test.ts) build and package the app; CI runs them.",
    );
  }
  return { steps, notes };
}

function passFile(): string {
  return path.join(
    git("rev-parse", "--absolute-git-dir"),
    "kern-check-changed-pass",
  );
}

function planHash(base: string, files: string[], steps: Step[]): string {
  const hash = createHash("sha256");
  hash.update(base);
  for (const file of files) {
    const full = path.join(ROOT, file);
    hash.update(
      `${file}:${existsSync(full) ? git("hash-object", file) : "deleted"}\n`,
    );
  }
  for (const step of steps) hash.update(`${step.cmd} ${step.args.join(" ")}\n`);
  return hash.digest("hex");
}

const running = new Set<ChildProcess>();

function killGroups(signal: NodeJS.Signals) {
  for (const child of running) {
    if (child.pid) {
      try {
        process.kill(-child.pid, signal);
      } catch {
        // Already gone.
      }
    }
  }
}

function runStep(step: Step, env: NodeJS.ProcessEnv) {
  return new Promise<{ ok: boolean; output: string; seconds: number }>(
    (resolve) => {
      const started = Date.now();
      const child = spawn(step.cmd, step.args, {
        cwd: ROOT,
        env,
        detached: true,
        stdio: ["ignore", "pipe", "pipe"],
      });
      running.add(child);
      if (child.pid) {
        try {
          os.setPriority(child.pid, NICE);
        } catch {
          // Lowering priority is best effort.
        }
      }
      const chunks: Buffer[] = [];
      child.stdout?.on("data", (chunk: Buffer) => chunks.push(chunk));
      child.stderr?.on("data", (chunk: Buffer) => chunks.push(chunk));
      const timer = setTimeout(() => {
        chunks.push(
          Buffer.from(`\nTIMEOUT after ${STEP_TIMEOUT_MS / 60_000} minutes\n`),
        );
        if (child.pid) process.kill(-child.pid, "SIGTERM");
      }, STEP_TIMEOUT_MS);
      const finish = (ok: boolean) => {
        clearTimeout(timer);
        running.delete(child);
        resolve({
          ok,
          output: Buffer.concat(chunks).toString("utf8"),
          seconds: (Date.now() - started) / 1000,
        });
      };
      child.on("error", (error) => {
        chunks.push(Buffer.from(String(error)));
        finish(false);
      });
      child.on("close", (code) => finish(code === 0));
    },
  );
}

function acquireLock(): () => void {
  const lock = path.join(
    git("rev-parse", "--absolute-git-dir"),
    "kern-check-changed.lock",
  );
  if (existsSync(lock)) {
    const pid = Number(readFileSync(lock, "utf8"));
    let alive = false;
    try {
      process.kill(pid, 0);
      alive = true;
    } catch {
      alive = false;
    }
    if (alive) {
      console.error(
        `Another check:changed is running here (pid ${pid}). Wait for it to finish.`,
      );
      process.exit(2);
    }
  }
  writeFileSync(lock, String(process.pid));
  return () => {
    try {
      unlinkSync(lock);
    } catch {
      // Already removed.
    }
  };
}

async function main() {
  const base = resolveBase();
  const files = changedFiles(base);
  if (files.length === 0) {
    console.log("No changes against the base: nothing to check.");
    return 0;
  }
  const { steps, notes } = planSteps(files);
  console.log(`${files.length} changed files, ${steps.length} steps:`);
  for (const step of steps) console.log(`  [${step.lane}] ${step.name}`);
  for (const note of notes) console.log(`note: ${note}`);
  if (steps.length === 0 || flag("dry-run")) return 0;

  const hash = planHash(base, files, steps);
  const cache = passFile();
  if (
    !flag("force") &&
    existsSync(cache) &&
    readFileSync(cache, "utf8") === hash
  ) {
    console.log(
      "Already passed on exactly these files. Use --force to run again.",
    );
    return 0;
  }

  const release = acquireLock();
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) {
    process.on(signal, () => {
      killGroups(signal);
      release();
      process.exit(130);
    });
  }

  const cores = os.availableParallelism();
  const env: NodeJS.ProcessEnv = { ...process.env };
  env.CARGO_BUILD_JOBS ??= String(cargoBudget(cores));

  // Rust and TypeScript chains run side by side only when cores and memory allow it.
  const lanes = Math.max(
    1,
    Math.min(2, Math.floor(os.freemem() / (6 * GIB)), Math.floor(cores / 2)),
  );
  const rustSteps = steps.filter((step) => step.lane === "rust");
  const tsSteps = steps.filter((step) => step.lane === "ts");
  let failed = false;

  const runLane = async (lane: Step[]) => {
    for (const step of lane) {
      const result = await runStep(step, env);
      console.log(
        `${result.ok ? "pass" : "FAIL"}  ${step.name}  (${result.seconds.toFixed(1)}s)`,
      );
      if (!result.ok) {
        failed = true;
        console.log(
          result.output.split("\n").slice(-OUTPUT_TAIL_LINES).join("\n"),
        );
        return;
      }
    }
  };

  if (lanes >= 2) {
    await Promise.all([runLane(rustSteps), runLane(tsSteps)]);
  } else {
    await runLane(rustSteps);
    if (!failed) await runLane(tsSteps);
  }
  release();

  if (failed) return 1;
  writeFileSync(cache, hash);
  console.log("All selected checks passed. CI still runs the full suite.");
  return 0;
}

process.exit(await main());

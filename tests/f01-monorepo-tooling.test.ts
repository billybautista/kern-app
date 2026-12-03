import { spawnSync } from "node:child_process";
import { accessSync, constants, existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

function readRepoFile(relativePath: string): string {
  return readFileSync(join(repoRoot, relativePath), "utf8");
}

function run(
  command: string,
  args: string[],
): { status: number | null; stdout: string; stderr: string } {
  const result = spawnSync(command, args, {
    cwd: repoRoot,
    encoding: "utf8",
    env: process.env,
  });
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function runShell(script: string): {
  status: number | null;
  stdout: string;
  stderr: string;
} {
  const result = spawnSync("bash", ["-lc", script], {
    cwd: repoRoot,
    encoding: "utf8",
    env: process.env,
  });
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function workspaceDependenciesBlock(cargoToml: string): string {
  const marker = "[workspace.dependencies]";
  const start = cargoToml.indexOf(marker);
  expect(start).toBeGreaterThanOrEqual(0);
  const after = cargoToml.slice(start + marker.length);
  const nextSection = after.search(/\n\[/);
  return nextSection === -1 ? after : after.slice(0, nextSection);
}

function dependencyEntry(block: string, name: string): string {
  const lines = block.split("\n");
  const startIdx = lines.findIndex((line) => {
    const trimmed = line.trimStart();
    return trimmed.startsWith(`${name} =`) || trimmed.startsWith(`${name}=`);
  });
  expect(
    startIdx,
    `missing workspace dependency: ${name}`,
  ).toBeGreaterThanOrEqual(0);
  const first = lines[startIdx] ?? "";
  if (!first.includes("{") || first.includes("}")) {
    return first;
  }
  const collected = [first];
  for (let i = startIdx + 1; i < lines.length; i += 1) {
    const line = lines[i] ?? "";
    collected.push(line);
    if (line.includes("}")) {
      break;
    }
  }
  return collected.join("\n");
}

describe("F-01 monorepo tooling", () => {
  it("Rust format check passes @AC-2", () => {
    const result = run("cargo", ["fmt", "--all", "--check"]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
  });

  it("Clippy passes with warnings denied @AC-3", () => {
    const result = run("cargo", [
      "clippy",
      "--workspace",
      "--all-targets",
      "--",
      "-D",
      "warnings",
    ]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
  });

  it("root TypeScript scripts succeed without packages @AC-4", () => {
    const commands = ["lint", "typecheck", "test", "build"] as const;
    for (const script of commands) {
      const result = run("pnpm", [script]);
      expect(result.status, `${script}\n${result.stdout}${result.stderr}`).toBe(
        0,
      );
    }
  }, 120_000);

  it("Biome is configured and checks the repository @AC-5", () => {
    expect(existsSync(join(repoRoot, "biome.json"))).toBe(true);
    const result = run("pnpm", ["exec", "biome", "check", "."]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
  });

  it("workspace Rust dependencies are declared and the workspace builds @AC-6", () => {
    const cargoToml = readRepoFile("Cargo.toml");
    expect(cargoToml).toContain('unsafe_code = "forbid"');
    expect(cargoToml).toContain('unwrap_used = "deny"');
    expect(cargoToml).toContain('expect_used = "deny"');

    const block = workspaceDependenciesBlock(cargoToml);
    const required = [
      "tokio",
      "tokio-util",
      "futures",
      "axum",
      "serde",
      "serde_json",
      "sqlx",
      "tracing",
      "tracing-subscriber",
      "tracing-appender",
      "thiserror",
      "anyhow",
      "specta",
      "ulid",
      "time",
      "directories",
      "regex",
      "walkdir",
      "notify",
      "portable-pty",
      "nix",
      "clap",
      "tempfile",
      "uuid",
    ] as const;

    for (const name of required) {
      dependencyEntry(block, name);
    }

    const tokio = dependencyEntry(block, "tokio");
    expect(tokio).toMatch(/features\s*=\s*\[[^\]]*"full"/);

    const tokioUtil = dependencyEntry(block, "tokio-util");
    expect(tokioUtil).toMatch(/features\s*=\s*\[[^\]]*"codec"/);

    const axum = dependencyEntry(block, "axum");
    expect(axum).toMatch(/features\s*=\s*\[[^\]]*"ws"/);

    const serde = dependencyEntry(block, "serde");
    expect(serde).toMatch(/features\s*=\s*\[[^\]]*"derive"/);

    const sqlx = dependencyEntry(block, "sqlx");
    for (const feature of [
      "sqlite",
      "runtime-tokio",
      "migrate",
      "macros",
    ] as const) {
      expect(sqlx).toContain(`"${feature}"`);
    }

    const tracingSubscriber = dependencyEntry(block, "tracing-subscriber");
    expect(tracingSubscriber).toContain('"env-filter"');
    expect(tracingSubscriber).toContain('"json"');

    const nix = dependencyEntry(block, "nix");
    expect(nix).toContain('"signal"');
    expect(nix).toContain('"process"');

    const clap = dependencyEntry(block, "clap");
    expect(clap).toMatch(/features\s*=\s*\[[^\]]*"derive"/);

    const specta = dependencyEntry(block, "specta");
    const hasTypescriptExport =
      /features\s*=\s*\[[^\]]*"typescript"/.test(specta) ||
      block.includes("specta-typescript");
    expect(hasTypescriptExport).toBe(true);

    // crates/core must stay pure (no IO, async runtime, database or CLI crates);
    // pure domain crates (e.g. serde, serde_json, thiserror, time) are added from F-08 onwards.
    const forbiddenInCore = [
      "tokio",
      "tokio-util",
      "futures",
      "axum",
      "sqlx",
      "tracing",
      "tracing-subscriber",
      "tracing-appender",
      "anyhow",
      "directories",
      "walkdir",
      "notify",
      "portable-pty",
      "nix",
      "clap",
      "tempfile",
    ] as const;
    const coreToml = readRepoFile("crates/core/Cargo.toml");
    for (const name of forbiddenInCore) {
      expect(coreToml).not.toMatch(new RegExp(`^\\s*${name}\\s*=`, "m"));
    }

    const build = run("cargo", ["build", "--workspace"]);
    expect(build.status, build.stdout + build.stderr).toBe(0);
  });

  it("CI workflow runs check.sh on macOS for main pushes and pull requests @AC-7", () => {
    const workflowPath = join(repoRoot, ".github/workflows/ci.yml");
    expect(existsSync(workflowPath)).toBe(true);
    const workflow = readRepoFile(".github/workflows/ci.yml");

    expect(workflow).toMatch(/on:\s*\n\s*push:/);
    expect(workflow).toMatch(/branches:\s*\[[^\]]*main[^\]]*\]/);
    expect(workflow).toContain("pull_request:");
    expect(workflow).toMatch(/runs-on:\s*macos-latest/);
    expect(workflow).toMatch(/rust-toolchain|rustup|dtolnay\/rust-toolchain/);
    expect(workflow).toMatch(/node-version(?:-file)?:\s*(?:24|\.nvmrc)/);
    expect(workflow).toMatch(/pnpm\/action-setup|packageManager|pnpm@/);
    expect(workflow).toMatch(/cache:\s*pnpm|pnpm store|actions\/cache/);
    expect(workflow).toMatch(
      /rust-cache|Swatinem\/rust-cache|cache.*cargo|Cargo/,
    );
    expect(workflow).toContain("pnpm install --frozen-lockfile");
    expect(workflow).toMatch(/scripts\/check\.sh/);
  });

  it("check.sh is executable @AC-8", () => {
    const scriptPath = join(repoRoot, "scripts/check.sh");
    expect(existsSync(scriptPath)).toBe(true);
    accessSync(scriptPath, constants.X_OK);
    const probe = runShell("test -x scripts/check.sh");
    expect(probe.status).toBe(0);
  });

  it("tooling config files and format script are present @AC-9", () => {
    const tsconfig = JSON.parse(readRepoFile("tsconfig.base.json")) as {
      compilerOptions?: Record<string, unknown>;
    };
    const compilerOptions = tsconfig.compilerOptions ?? {};
    expect(compilerOptions.strict).toBe(true);
    expect(compilerOptions.noUncheckedIndexedAccess).toBe(true);
    expect(compilerOptions.exactOptionalPropertyTypes).toBe(true);
    expect(compilerOptions.moduleResolution).toBe("bundler");
    expect(compilerOptions.target).toBe("ES2023");

    const biome = JSON.parse(readRepoFile("biome.json")) as {
      formatter?: { indentStyle?: string; indentWidth?: number };
      javascript?: {
        formatter?: { quoteStyle?: string; indentWidth?: number };
      };
      linter?: { rules?: { suspicious?: { noExplicitAny?: string } } };
    };
    expect(biome.formatter?.indentStyle).toBe("space");
    expect(biome.formatter?.indentWidth).toBe(2);
    expect(biome.javascript?.formatter?.quoteStyle).toBe("double");
    expect(biome.javascript?.formatter?.indentWidth).toBe(2);
    expect(biome.linter?.rules?.suspicious?.noExplicitAny).toBe("error");

    expect(existsSync(join(repoRoot, "vitest.shared.ts"))).toBe(true);
    const vitestShared = readRepoFile("vitest.shared.ts");
    expect(vitestShared).toContain("defineConfig");
    expect(vitestShared).toContain("sharedConfig");

    const rustfmt = readRepoFile("rustfmt.toml");
    expect(rustfmt).toMatch(/edition\s*=\s*"2024"/);
    expect(rustfmt).toMatch(/max_width\s*=\s*100/);

    const packageJson = JSON.parse(readRepoFile("package.json")) as {
      scripts?: Record<string, string>;
      devDependencies?: Record<string, string>;
    };
    expect(packageJson.scripts?.format).toContain("biome format --write");
    expect(packageJson.devDependencies?.typescript).toBeTruthy();
    expect(packageJson.devDependencies?.vitest).toBeTruthy();
    expect(packageJson.devDependencies?.["@biomejs/biome"]).toBeTruthy();

    const formatCheck = run("pnpm", ["exec", "biome", "check", "."]);
    expect(formatCheck.status, formatCheck.stdout + formatCheck.stderr).toBe(0);
  });

  it("README Checks section documents scripts/check.sh @AC-10", () => {
    const readme = readRepoFile("README.md");
    const checksHeading = readme.search(/^## Checks\b/m);
    expect(checksHeading).toBeGreaterThanOrEqual(0);
    const afterChecks = readme.slice(checksHeading);
    const nextHeading = afterChecks.search(/\n##\s+/);
    const checksSection =
      nextHeading === -1 ? afterChecks : afterChecks.slice(0, nextHeading);
    expect(checksSection).toContain("scripts/check.sh");
  });
});

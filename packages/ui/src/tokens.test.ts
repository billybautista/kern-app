import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { ALL_TOKENS, TOKENS } from "./tokens";

const tokensCssPath = join(
  dirname(fileURLToPath(import.meta.url)),
  "tokens.css",
);

function parseBlocks(
  css: string,
): Array<{ selector: string; vars: Set<string> }> {
  const withoutComments = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const blocks: Array<{ selector: string; vars: Set<string> }> = [];
  const blockRegex = /([^{}]+)\{([^{}]+)\}/g;

  for (const match of withoutComments.matchAll(blockRegex)) {
    const selector = (match[1] ?? "").trim();
    const body = match[2] ?? "";
    const vars = new Set<string>();
    for (const varMatch of body.matchAll(/(--kern-[a-z0-9-]+)\s*:/g)) {
      if (varMatch[1] !== undefined) {
        vars.add(varMatch[1]);
      }
    }
    blocks.push({ selector, vars });
  }

  return blocks;
}

describe("design tokens @AC-1", () => {
  const css = readFileSync(tokensCssPath, "utf8");
  const blocks = parseBlocks(css);

  const darkBlock = blocks.find((b) =>
    b.selector.includes(':root[data-theme="dark"]'),
  );
  const lightBlock = blocks.find((b) =>
    b.selector.includes(':root[data-theme="light"]'),
  );

  it("defines every color token in both dark and light themes @AC-1", () => {
    expect(darkBlock).toBeDefined();
    expect(lightBlock).toBeDefined();

    const darkColors = [...(darkBlock?.vars ?? [])]
      .filter((v) => v.startsWith("--kern-color-"))
      .sort();
    const lightColors = [...(lightBlock?.vars ?? [])]
      .filter((v) => v.startsWith("--kern-color-"))
      .sort();

    expect(darkColors).toEqual([...TOKENS.color].sort());
    expect(lightColors).toEqual(darkColors);
  });

  it("defines every shadow token in both dark and light themes @AC-1", () => {
    const darkShadows = [...(darkBlock?.vars ?? [])]
      .filter((v) => v.startsWith("--kern-shadow-"))
      .sort();
    const lightShadows = [...(lightBlock?.vars ?? [])]
      .filter((v) => v.startsWith("--kern-shadow-"))
      .sort();

    expect(darkShadows).toEqual([...TOKENS.shadow].sort());
    expect(lightShadows).toEqual(darkShadows);
  });

  it("matches the TypeScript TOKENS export with every variable declared in tokens.css @AC-1", () => {
    const cssVars = new Set<string>();
    for (const block of blocks) {
      for (const name of block.vars) {
        cssVars.add(name);
      }
    }

    expect([...cssVars].sort()).toEqual([...ALL_TOKENS].sort());
  });
});

import { expect, type Page, test } from "@playwright/test";
import { controlPost, controlRequests } from "./double-control.ts";

const BIG_LINES = 5000;

function bigFile(changed: boolean): string {
  return Array.from({ length: BIG_LINES }, (_, index) =>
    changed && index % 50 === 0 ? `line ${index} CHANGED` : `line ${index}`,
  ).join("\n");
}

function file(path: string, original: string, modified: string) {
  return {
    path,
    status: "modified",
    additions: 1,
    deletions: 0,
    binary: false,
    truncated: false,
    original,
    modified,
  };
}

async function openDiffTab(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("feature-row").click();
  await expect(page.getByTestId("feature-follow")).toBeVisible({
    timeout: 15_000,
  });
  const tab = page.getByRole("tab", { name: "Diff" });
  if (!(await tab.isVisible())) {
    await page.getByRole("button", { name: "Panel derecho" }).click();
  }
  await tab.click();
}

test.beforeEach(async () => {
  await controlPost("/__control/reset");
  await controlPost("/__control/repo-view", {
    diffs: {
      "repo-api": [
        file("src/api.rs", "fn a() {}\n", "fn a() {}\nfn build() {}\n"),
        file("big.txt", bigFile(false), bigFile(true)),
      ],
      "repo-web": [file("src/web.ts", "const a = 1;\n", "const a = 2;\n")],
    },
    files: {
      "README.md": "# Fixture",
      "src/api.rs": "fn a() {}\n",
    },
  });
});

test("a feature with two repos switches repo and a line comment asks the right Developer for a change @AC-1", async ({
  page,
}) => {
  await openDiffTab(page);
  await expect(page.getByRole("button", { name: /src\/api\.rs/ })).toBeVisible({
    timeout: 15_000,
  });

  await page.getByRole("button", { name: "repo-web", exact: true }).click();
  await expect(
    page.getByRole("button", { name: /src\/web\.ts/ }),
  ).toBeVisible();
  await page.getByRole("button", { name: "repo-api", exact: true }).click();
  await page.getByRole("button", { name: /src\/api\.rs/ }).click();

  await page
    .locator(".cm-lineNumbers .cm-gutterElement", { hasText: "2" })
    .first()
    .click();
  await page.getByLabel("Comentario").fill("Rename build to compile");
  await page.getByRole("button", { name: "Agregar comentario" }).click();
  await page.getByRole("button", { name: "Pedir cambio al Developer" }).click();

  await expect(page.getByRole("status")).toBeVisible();
  const sent = (await controlRequests()).filter(
    (request) => request.method === "feature.request_change",
  );
  expect(sent).toHaveLength(1);
  expect(sent[0]?.params).toMatchObject({ repoId: "repo-api", revision: 1 });
  expect(String(sent[0]?.params.description)).toContain("src/api.rs:2");
  expect(String(sent[0]?.params.description)).toContain(
    "Rename build to compile",
  );
});

test("a diff of 5,000 lines opens in under 300 ms @AC-2", async ({ page }) => {
  await openDiffTab(page);
  await expect(page.getByRole("button", { name: /big\.txt/ })).toBeVisible({
    timeout: 15_000,
  });
  const elapsed = await page.evaluate(async () => {
    const button = Array.from(document.querySelectorAll("button")).find(
      (candidate) => candidate.textContent?.includes("big.txt"),
    );
    if (button === undefined) {
      throw new Error("big.txt not listed");
    }
    const started = performance.now();
    button.click();
    await new Promise<void>((resolve, reject) => {
      const deadline = started + 5000;
      const check = () => {
        const text =
          document.querySelector("[data-testid=diff-editor]")?.textContent ??
          "";
        if (text.includes("line 0 CHANGED")) {
          resolve();
        } else if (performance.now() > deadline) {
          reject(new Error("diff never rendered"));
        } else {
          requestAnimationFrame(check);
        }
      };
      check();
    });
    return performance.now() - started;
  });
  expect(elapsed).toBeLessThan(300);
});

import { expect, type Page, test } from "@playwright/test";
import { openSteps } from "./double-control.ts";

function controlUrl(): string {
  const url = process.env.CONTROL_URL;
  if (url === undefined || url.length === 0) {
    throw new Error("CONTROL_URL environment variable is required");
  }
  return url;
}

async function controlPost(
  path: string,
  body: Record<string, unknown> = {},
): Promise<void> {
  const response = await fetch(`${controlUrl()}${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!response.ok) {
    throw new Error(`control POST ${path} failed with ${response.status}`);
  }
}

async function sentRequests(
  method: string,
): Promise<Array<{ method: string; params: Record<string, unknown> }>> {
  const response = await fetch(`${controlUrl()}/__control/requests`);
  const data = (await response.json()) as {
    requests: Array<{ method: string; params: Record<string, unknown> }>;
  };
  return data.requests.filter((request) => request.method === method);
}

async function openApp(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
}

async function openFeatureFromList(page: Page): Promise<void> {
  await page.getByTestId("feature-row").click();
  await expect(page.getByTestId("feature-follow")).toBeVisible({
    timeout: 15_000,
  });
  await openSteps(page);
}

async function clockSeconds(page: Page): Promise<number> {
  const text = (await page.getByTestId("execution-clock").textContent()) ?? "";
  const parts = text.split(":").map(Number);
  return parts.reduce((total, part) => total * 60 + part, 0);
}

function stepStatus(page: Page, stepId: string) {
  return page.locator(
    `[data-testid="timeline-step"][data-step-id="${stepId}"]`,
  );
}

const DELIVERY_JSON = JSON.stringify(
  {
    repos: [
      {
        repoId: "repo-1",
        repoName: "app",
        commitMessage: "feat(f-1): Buscador",
        prTitle: "[F-1] Buscador",
        prBody: "## Buscador\n\nCambios en app.",
        changes: [
          {
            path: "src/search.ts",
            status: "added",
            additions: 20,
            deletions: 0,
          },
        ],
      },
    ],
  },
  null,
  2,
);

test.beforeEach(async () => {
  await controlPost("/__control/reset");
});

test("lists the feature, advances the timeline live and unblocks the feature from the inbox @AC-1 @WS-DOUBLE", async ({
  page,
}) => {
  await openApp(page);
  const row = page.getByTestId("feature-row");
  await expect(row).toContainText("Buscador");
  await expect(row).toContainText("En ejecución");
  await openFeatureFromList(page);

  await expect(page.getByTestId("feature-progress")).toHaveText(
    "2 de 4 pasos · 50 %",
  );
  await expect(stepStatus(page, "dev")).toHaveAttribute(
    "data-status",
    "running",
  );

  await controlPost("/__control/advance");
  await expect(stepStatus(page, "dev")).toHaveAttribute("data-status", "done");
  await expect(stepStatus(page, "review")).toHaveAttribute(
    "data-status",
    "running",
  );
  await expect(page.getByTestId("feature-progress")).toHaveText(
    "3 de 4 pasos · 75 %",
  );

  await controlPost("/__control/task", {
    id: "task-q1",
    kind: "question",
    title: "¿Qué ruta usamos?",
    instructionsMd: "Elegí la ruta de la API.",
  });
  await expect(page.getByTestId("sidebar-inbox-count")).toHaveText("1");
  await expect(page.getByTestId("feature-waits-for-you")).toBeVisible();
  await expect(page.getByTestId("feature-focus")).toHaveAttribute(
    "data-feature-status",
    "waiting_for_user",
  );

  await page.getByTestId("sidebar-inbox").click();
  const card = page.getByTestId("task-card");
  await expect(card).toContainText("¿Qué ruta usamos?");
  const send = card.getByTestId("task-send-answer");
  await expect(send).toBeDisabled();
  await card.getByTestId("task-answer").fill("Usemos /v2/search");
  await send.click();

  await expect(page.getByTestId("task-card")).toHaveCount(0);
  await expect(page.getByTestId("sidebar-inbox-count")).toHaveCount(0);
  const responses = await sentRequests("task.respond");
  expect(responses).toHaveLength(1);
  expect(responses[0]?.params).toMatchObject({
    id: "task-q1",
    text: "Usemos /v2/search",
  });

  await page.getByTestId("sidebar-home").click();
  await page.getByTestId("feature-row").click();
  await expect(page.getByTestId("feature-focus")).toHaveAttribute(
    "data-feature-status",
    "running",
  );
  await expect(page.getByTestId("feature-waits-for-you")).toHaveCount(0);
});

test("pausing freezes the execution clock and resuming continues it @AC-2 @WS-DOUBLE", async ({
  page,
}) => {
  await openApp(page);
  await openFeatureFromList(page);
  await expect(page.getByTestId("feature-resume")).toHaveCount(0);

  await page.getByTestId("feature-pause").click();
  await expect(page.getByTestId("feature-resume")).toBeVisible();
  await expect(page.getByTestId("feature-pause")).toHaveCount(0);
  await expect(page.getByTestId("execution-clock")).toHaveAttribute(
    "data-running",
    "false",
  );
  const frozen = await page.getByTestId("execution-clock").textContent();
  await page.waitForTimeout(2300);
  expect(await page.getByTestId("execution-clock").textContent()).toBe(frozen);

  await page.getByTestId("feature-resume").click();
  await expect(page.getByTestId("execution-clock")).toHaveAttribute(
    "data-running",
    "true",
  );
  const before = await clockSeconds(page);
  await expect
    .poll(() => clockSeconds(page), { timeout: 5000 })
    .toBeGreaterThan(before + 1);

  expect(await sentRequests("feature.pause")).toHaveLength(1);
  expect(await sentRequests("feature.resume")).toHaveLength(1);
});

test("cancelling asks for confirmation first @AC-2 @WS-DOUBLE", async ({
  page,
}) => {
  await openApp(page);
  await openFeatureFromList(page);
  await page.getByTestId("feature-more").click();
  await page.getByTestId("feature-cancel").click();
  await page.getByRole("button", { name: "Seguir con la task" }).click();
  expect(await sentRequests("feature.cancel")).toHaveLength(0);

  await page.getByTestId("feature-more").click();
  await page.getByTestId("feature-cancel").click();
  await page.getByTestId("feature-cancel-confirm").click();
  await expect(page.getByTestId("feature-focus")).toHaveAttribute(
    "data-feature-status",
    "cancelled",
  );
  expect(await sentRequests("feature.cancel")).toHaveLength(1);
  await expect(page.getByTestId("feature-pause")).toHaveCount(0);
  await expect(page.getByTestId("feature-more")).toHaveCount(0);
});

test("sends the edited PR text when the delivery is approved, once, never by default @AC-4 @WS-DOUBLE", async ({
  page,
}) => {
  await openApp(page);
  await openFeatureFromList(page);
  await controlPost("/__control/task", {
    id: "task-delivery",
    kind: "delivery_approval",
    step: "delivery",
    title: "Aprobar entrega de F-1",
    instructionsMd: `Revisá y editá los textos.\n\n\`\`\`json\n${DELIVERY_JSON}\n\`\`\``,
    options: [
      { id: "approve", label: "Aprobar" },
      { id: "reject", label: "Rechazar" },
    ],
  });

  const card = page.getByTestId("task-card");
  await expect(card).toBeVisible();
  await expect(card.getByTestId("delivery-changes")).toContainText(
    "src/search.ts",
  );
  await expect(card.getByTestId("delivery-commit")).toHaveValue(
    "feat(f-1): Buscador",
  );
  expect(await sentRequests("task.respond")).toHaveLength(0);

  const title = card.getByTestId("delivery-pr-title");
  await title.fill(" ");
  await expect(card.locator('[data-option-id="approve"]')).toBeDisabled();
  await title.fill("[F-1] Buscador editado");
  await title.press("Enter");
  expect(await sentRequests("task.respond")).toHaveLength(0);

  await card.locator('[data-option-id="approve"]').dblclick();
  await expect(page.getByTestId("task-card")).toHaveCount(0);
  const responses = await sentRequests("task.respond");
  expect(responses).toHaveLength(1);
  expect(responses[0]?.params).toMatchObject({
    id: "task-delivery",
    selectedOption: "approve",
    data: {
      repos: [
        {
          repoId: "repo-1",
          commitMessage: "feat(f-1): Buscador",
          prTitle: "[F-1] Buscador editado",
          prBody: "## Buscador\n\nCambios en app.",
        },
      ],
    },
  });
});

test("falls back to the Markdown and allows approving a delivery that cannot be parsed @AC-4 @WS-DOUBLE", async ({
  page,
}) => {
  await openApp(page);
  await openFeatureFromList(page);
  await controlPost("/__control/task", {
    id: "task-delivery-raw",
    kind: "delivery_approval",
    title: "Aprobar entrega de F-1",
    instructionsMd: "Revisá la entrega.\n\n```json\n{roto\n```",
    options: [
      { id: "approve", label: "Aprobar" },
      { id: "reject", label: "Rechazar" },
    ],
  });
  const card = page.getByTestId("task-card");
  await expect(card).toContainText("No se pudieron leer los textos");
  await expect(card.getByTestId("delivery-pr-title")).toHaveCount(0);
  await card.locator('[data-option-id="approve"]').click();
  await expect(page.getByTestId("task-card")).toHaveCount(0);
  const responses = await sentRequests("task.respond");
  expect(responses).toHaveLength(1);
  expect(responses[0]?.params).toMatchObject({ selectedOption: "approve" });
  expect(responses[0]?.params).not.toHaveProperty("data");
});

test("shows variable names and host in the permission dialog and never asks for values @AC-5 @WS-DOUBLE", async ({
  page,
}) => {
  await openApp(page);
  await openFeatureFromList(page);
  await controlPost("/__control/task", {
    id: "task-permission",
    kind: "permission",
    title: "Permitir migración",
    instructionsMd:
      "Comando: pnpm db:migrate\nVariables: DATABASE_URL, STRIPE_API_KEY\nHost de la base: db.internal:5432",
    options: [
      { id: "approve_once", label: "Permitir esta vez" },
      { id: "deny", label: "Denegar" },
    ],
  });

  const card = page.getByTestId("task-card");
  const details = card.getByTestId("permission-details");
  await expect(details).toContainText("pnpm db:migrate");
  await expect(details).toContainText("DATABASE_URL");
  await expect(details).toContainText("STRIPE_API_KEY");
  await expect(details).toContainText("db.internal:5432");
  await expect(card.locator("input, textarea")).toHaveCount(0);
  await expect(card).toContainText("Nunca pide ni muestra los valores");
  expect(await sentRequests("task.respond")).toHaveLength(0);

  await card.locator('[data-option-id="deny"]').click();
  await expect(page.getByTestId("task-card")).toHaveCount(0);
  const responses = await sentRequests("task.respond");
  expect(responses).toHaveLength(1);
  expect(responses[0]?.params).toMatchObject({
    id: "task-permission",
    selectedOption: "deny",
  });
});

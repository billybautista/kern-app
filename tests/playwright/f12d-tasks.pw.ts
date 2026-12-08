import { expect, type Page, test } from "@playwright/test";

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

async function openFeature(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("feature-row").click();
  await expect(page.getByTestId("feature-follow")).toBeVisible({
    timeout: 15_000,
  });
}

test.beforeEach(async () => {
  await controlPost("/__control/reset");
});

test("tasks and the percentage advance live, and the queue notice appears and goes away @AC-7 @WS-DOUBLE", async ({
  page,
}) => {
  await openFeature(page);
  // No tasks yet: no section and the plain percentage (2 of 4 steps).
  await expect(page.getByTestId("feature-tasks-count")).toHaveCount(0);
  await expect(page.getByTestId("feature-progress")).toContainText("50 %");
  await expect(page.getByTestId("feature-queued")).toHaveCount(0);

  await controlPost("/__control/tasks", {
    tasks: [
      { id: "t1", title: "Crear el hook", status: "running" },
      { id: "t2", title: "Conectar la vista", size: "delicate" },
    ],
  });
  await expect(page.getByTestId("feature-tasks-count")).toHaveText(
    "0 de 2 tasks",
  );
  await expect(page.getByTestId("feature-task")).toHaveCount(2);
  await expect(
    page.locator('[data-testid="feature-task"][data-task-id="t1"]'),
  ).toHaveAttribute("data-status", "running");
  await expect(
    page.locator('[data-testid="feature-task"][data-task-id="t2"]'),
  ).toContainText("Delicada");
  await expect(
    page.locator('[data-testid="feature-task"][data-task-id="t1"]'),
  ).not.toContainText("Delicada");
  await expect(page.getByTestId("feature-progress")).toContainText("50 %");

  await controlPost("/__control/task-status", { id: "t1", status: "done" });
  await expect(page.getByTestId("feature-tasks-count")).toHaveText(
    "1 de 2 tasks",
  );
  await expect(page.getByTestId("feature-progress")).toContainText(
    "2 de 4 pasos · 62 %",
  );

  await controlPost("/__control/task-status", { id: "t2", status: "done" });
  await expect(page.getByTestId("feature-tasks-count")).toHaveText(
    "2 de 2 tasks",
  );
  await expect(page.getByTestId("feature-progress")).toContainText("75 %");

  await controlPost("/__control/waiting", { waitingFor: "agent" });
  await expect(page.getByTestId("feature-queued")).toBeVisible();
  await expect(page.getByTestId("feature-queue-notice")).toContainText(
    "lugar libre de agente",
  );
  await controlPost("/__control/waiting", { waitingFor: "heavy" });
  await expect(page.getByTestId("feature-queue-notice")).toContainText(
    "otra compilación o corrida de tests",
  );
  await controlPost("/__control/waiting", { waitingFor: null });
  await expect(page.getByTestId("feature-queued")).toHaveCount(0);
  await expect(page.getByTestId("feature-queue-notice")).toHaveCount(0);
});

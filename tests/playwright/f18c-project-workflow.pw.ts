import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, type Page, test } from "@playwright/test";
import {
  controlPost,
  controlRequests,
  createTaskFromComposer,
} from "./double-control.ts";

const completo = readFileSync(
  join(process.cwd(), "templates/completo.yaml"),
  "utf8",
);

const PROVIDER = {
  id: "claude",
  name: "Claude",
  installed: true,
  version: "1.0.0",
  authenticated: "authenticated",
  statusNote: null,
  capabilities: {
    liveSession: true,
    resume: true,
    structuredOutput: true,
    steer: true,
    interrupt: true,
    interactivePermissions: true,
    tokenUsage: true,
    cost: false,
  },
  models: [{ id: "opus", name: "Opus", isDefault: true, efforts: [] }],
  checkedAt: "2026-01-01T00:00:00Z",
};

async function createProject(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog.getByTestId("project-save").click();
  await expect(page.getByTestId("project-view")).toBeVisible();
}

/** A session with one message and one task whose sized brief is ready. */
async function createSizedTask(
  page: Page,
  size: "small" | "large",
): Promise<void> {
  await controlPost("/__control/size", {
    suggested: size,
    reason: "Por lo que toca.",
    chosen: null,
    effective: size,
    promotionReasons: [],
    splitRequested: false,
  });
  await createProject(page);
  await page.getByTestId("project-new-thread").click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Quiero reportes");
  await composer.press("Enter");
  await expect(composer).toHaveValue("");
  await composer.fill("Reporte de ventas");
  await createTaskFromComposer(page);
  await expect(page.getByTestId("task-size")).toBeVisible();
}

/** The session `createSizedTask` made; "General" has one of its own. */
async function openCreatedSession(page: Page): Promise<void> {
  await page
    .locator('[data-testid="sidebar-thread"][data-thread-id="thread-2"]')
    .click();
}

async function sent(method: string): Promise<Record<string, unknown>[]> {
  return (await controlRequests())
    .filter((request) => request.method === method)
    .map((request) => request.params);
}

test.beforeEach(async () => {
  await controlPost("/__control/reset");
  await controlPost("/__control/providers", { providers: [PROVIDER] });
  await controlPost("/__control/templates", {
    templates: [
      {
        id: "completo",
        name: "Completo",
        description: "",
        source: "builtin",
        yaml: completo,
      },
    ],
  });
});

test("saves a model and a step, and keeps them when a guarantee is broken @AC-5", async ({
  page,
}) => {
  await createProject(page);
  const workflow = page.getByTestId("project-workflow");
  await expect(workflow).toHaveAttribute("data-configured", "false");
  const review = page.getByTestId("project-role-review").getByRole("checkbox");
  await expect(review).toBeChecked();
  await expect(
    page.getByTestId("project-role-developers").getByRole("checkbox"),
  ).toBeDisabled();

  await review.click();
  await expect(review).not.toBeChecked();
  await expect(workflow).toHaveAttribute("data-configured", "true");
  await page
    .getByTestId("project-role-developers")
    .getByRole("combobox", { name: "Modelo de Developer" })
    .click();
  await page.getByRole("option", { name: "Opus" }).click();
  await expect
    .poll(async () =>
      String((await sent("project.update")).at(-1)?.workflowYaml),
    )
    .toContain("opus");
  const saved = String((await sent("project.update")).at(-1)?.workflowYaml);
  expect(saved).not.toContain("deliverable: review");

  await page.reload();
  await page
    .getByTestId("sidebar-project-open")
    .filter({ hasText: "Tienda" })
    .click();
  await expect(review).not.toBeChecked();
  await expect(
    page
      .getByTestId("project-role-developers")
      .getByRole("combobox", { name: "Modelo de Developer" }),
  ).toContainText("Opus");

  const updates = (await sent("project.update")).length;
  await page.getByTestId("project-workflow-customize").click();
  await expect(page.getByTestId("workflow-editor")).toBeVisible();
  await page.getByRole("button", { name: "Quitar delivery_approval" }).click();
  await expect(page.getByTestId("workflow-errors")).toContainText(
    "Falta la aprobación de la entrega",
  );
  await expect(page.getByTestId("workflow-execute")).toBeDisabled();
  expect(await sent("project.update")).toHaveLength(updates);
});

test("shows the suggested size and keeps the one the user picks @AC-6", async ({
  page,
}) => {
  await createSizedTask(page, "small");
  const panel = page.getByTestId("task-size");
  await expect(
    page.getByTestId("chat-view").getByTestId("task-size"),
  ).toBeVisible();
  await expect(page.getByTestId("task-thread")).toHaveCount(0);
  await expect(page.getByTestId("feature-brief-section")).toHaveCount(0);
  await expect(page.getByTestId("task-size-reason")).toContainText(
    "Por lo que toca.",
  );
  await panel.getByRole("combobox", { name: "Tamaño" }).click();
  await page.getByRole("option", { name: "Normal" }).click();
  await expect(panel).toHaveAttribute("data-effective-size", "normal");
  await expect(
    page.getByTestId("task-thread").getByTestId("task-size"),
  ).toBeVisible();
  expect((await sent("feature.set_size")).at(-1)).toMatchObject({
    briefVersion: 1,
    size: "normal",
  });

  await page.reload();
  await openCreatedSession(page);
  await expect(panel).toHaveAttribute("data-effective-size", "normal");
});

test("splits a large task from the task, in the same session @AC-8", async ({
  page,
}) => {
  await createSizedTask(page, "large");
  await page.getByTestId("task-split").click();
  // A small plan reads and confirms in the chat itself.
  const card = page.getByTestId("backlog-card");
  await expect(
    card.getByTestId("plan-summary-tasks").getByRole("listitem"),
  ).toHaveCount(2);
  await expect(card.getByTestId("backlog-card-approve")).toBeVisible();
  const [request] = await sent("thread.backlog_message");
  expect(request).toMatchObject({
    threadId: "thread-2",
    splitFeatureId: "feat-thread-2-1",
  });
  expect(await sent("feature.start")).toHaveLength(0);
});

test("answers brief and plan with one decision @AC-4", async ({ page }) => {
  await createSizedTask(page, "small");
  await controlPost("/__control/task", {
    id: "pair-1",
    featureId: "feat-thread-2-1",
    step: "brief_plan",
    kind: "approval",
    title: "Aprobar brief y plan",
    instructionsMd:
      '## Brief v1\n\nUn reporte.\n\n## Plan 1\n\n```json\n{"repos":[{"repo":"app","steps":["Crear el reporte"]}]}\n```',
    options: [
      { id: "approve", label: "Aprobar brief y plan" },
      { id: "revise_brief", label: "Cambiar el brief" },
      { id: "revise_plan", label: "Cambiar el plan" },
    ],
  });
  await page.reload();
  await openCreatedSession(page);
  const card = page.getByTestId("task-card");
  await expect(card).toContainText("Crear el reporte");
  await expect(
    card.getByRole("button", { name: "Cambiar el plan" }),
  ).toBeDisabled();
  await card.getByRole("button", { name: "Aprobar brief y plan" }).click();
  expect((await sent("task.respond")).at(-1)).toMatchObject({
    id: "pair-1",
    selectedOption: "approve",
  });
});

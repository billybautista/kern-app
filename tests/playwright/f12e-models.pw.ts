import { expect, type Page, test } from "@playwright/test";
import { controlPost, controlRequests, openFeature } from "./double-control.ts";

function provider(
  id: string,
  name: string,
  models: string[],
  installed = true,
): Record<string, unknown> {
  return {
    id,
    name,
    installed,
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
    models: models.map((model, index) => ({
      id: model.toLowerCase(),
      name: model,
      isDefault: index === 0,
      efforts: [],
    })),
    checkedAt: "2026-01-01T00:00:00Z",
  };
}

const PROVIDERS = [
  provider("claude", "Claude", ["Sonnet", "Opus"]),
  provider("codex", "Codex", ["GPT Fast", "GPT Deep"]),
  provider("gemini", "Gemini", ["Flash"], false),
];

const PLAN = {
  repos: [
    {
      repo: "app",
      steps: ["Crear el hook", "Conectar la vista"],
      likelyFiles: ["src/hook.ts"],
      risks: [],
      tasks: [
        {
          id: "t1",
          title: "Crear el hook",
          size: "normal",
          files: [],
          criteria: [],
        },
        {
          id: "t2",
          title: "Conectar la vista",
          size: "delicate",
          files: [],
          criteria: [],
        },
      ],
    },
  ],
};

async function choose(
  page: Page,
  select: string,
  option: string,
): Promise<void> {
  await page.getByRole("combobox", { name: select }).click();
  await page.getByRole("option", { name: option }).click();
}

function taskRow(page: Page, testId: string, id: string) {
  return page.locator(`[data-testid="${testId}"][data-task-id="${id}"]`);
}

test.beforeEach(async () => {
  await controlPost("/__control/reset");
  await controlPost("/__control/providers", { providers: PROVIDERS });
});

test("the model of a task changes at plan approval and goes back to the one of its size @PLAN-MODEL @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/planned-tasks", {
    tasks: [
      { id: "t1", title: "Crear el hook", provider: "claude", model: "sonnet" },
      {
        id: "t2",
        title: "Conectar la vista",
        size: "delicate",
        provider: "claude",
        model: "opus",
      },
    ],
  });
  await controlPost("/__control/task", {
    id: "plan-1",
    kind: "approval",
    title: "Aprobar el plan",
    instructionsMd: `Este es el plan.\n\n\`\`\`json\n${JSON.stringify(PLAN)}\n\`\`\``,
    options: [{ id: "approve", label: "Aprobar el plan" }],
  });
  await openFeature(page);

  const models = page
    .getByTestId("plan-task")
    .getByTestId("task-model-summary");
  await expect(models).toHaveText(["Claude · Sonnet", "Claude · Opus"]);
  // The picker stays closed until asked for.
  await expect(
    page.getByTestId("plan-tasks").getByRole("combobox"),
  ).toHaveCount(0);

  await page
    .getByRole("button", { name: "Cambiar el modelo de Crear el hook" })
    .click();
  await choose(page, "IA de Crear el hook", "Codex");
  await expect(models.first()).toHaveText("Codex · modelo predeterminado");
  await choose(page, "Modelo de Crear el hook", "GPT Deep");
  await expect(models.first()).toHaveText("Codex · GPT Deep");
  await expect(page.getByTestId("plan-task").first()).toContainText(
    "(elegido)",
  );
  // The second task is untouched.
  await expect(models.nth(1)).toHaveText("Claude · Opus");

  // A provider that is not installed cannot be picked.
  await page.getByRole("combobox", { name: "IA de Crear el hook" }).click();
  await expect(
    page.getByRole("option", { name: "Gemini (no instalado)" }),
  ).toHaveAttribute("aria-disabled", "true");
  await page.keyboard.press("Escape");

  const sent = (await controlRequests()).filter(
    (request) => request.method === "feature.set_task_model",
  );
  expect(sent.map((request) => request.params)).toEqual([
    { featureId: "feat-1", repoId: "repo-1", taskId: "t1", provider: "codex" },
    {
      featureId: "feat-1",
      repoId: "repo-1",
      taskId: "t1",
      provider: "codex",
      model: "gpt deep",
    },
  ]);

  await page.getByTestId("task-model-reset").click();
  await expect(models.first()).toHaveText("Claude · Sonnet");
  await expect(page.getByTestId("plan-task").first()).not.toContainText(
    "(elegido)",
  );
  const last = (await controlRequests())
    .filter((request) => request.method === "feature.set_task_model")
    .at(-1);
  expect(last?.params).toEqual({
    featureId: "feat-1",
    repoId: "repo-1",
    taskId: "t1",
  });
});

test("the model of a task changes in the panel, and a finished task stays read-only @PANEL-MODEL @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/tasks", {
    tasks: [
      {
        id: "t1",
        title: "Crear el hook",
        status: "done",
        provider: "claude",
        model: "sonnet",
      },
      {
        id: "t2",
        title: "Conectar la vista",
        status: "running",
        provider: "claude",
        model: "opus",
        attempts: 2,
        escalated: true,
      },
      {
        id: "t3",
        title: "Escribir los tests",
        provider: "claude",
        model: "sonnet",
      },
    ],
  });
  await openFeature(page);

  await expect(taskRow(page, "feature-task", "t1")).toContainText(
    "Claude · Sonnet",
  );
  await expect(
    taskRow(page, "feature-task", "t1").getByTestId("task-model-toggle"),
  ).toHaveCount(0);
  await expect(
    taskRow(page, "feature-task", "t3").getByTestId("task-retry-note"),
  ).toHaveCount(0);
  const note = taskRow(page, "feature-task", "t2").getByTestId(
    "task-retry-note",
  );
  await expect(note).toContainText("Intentos fallidos: 2");
  await expect(note).toContainText("Pasó al modelo del tamaño de arriba");

  // A running task: the change applies to its next attempt.
  await page
    .getByRole("button", { name: "Cambiar el modelo de Conectar la vista" })
    .click();
  await expect(page.getByTestId("task-model-next-attempt")).toContainText(
    "próximo intento",
  );
  await choose(page, "IA de Conectar la vista", "Codex");
  await expect(
    taskRow(page, "feature-task", "t2").getByTestId("task-model-summary"),
  ).toHaveText("Codex · modelo predeterminado");

  await page
    .getByRole("button", { name: "Cambiar el modelo de Escribir los tests" })
    .click();
  await choose(page, "Modelo de Escribir los tests", "Opus");
  await expect(
    taskRow(page, "feature-task", "t3").getByTestId("task-model-summary"),
  ).toHaveText("Claude · Opus");
});

test("the usage limit notice appears with the provider and the reset, and goes away @LIMIT-NOTICE @WS-DOUBLE", async ({
  page,
}) => {
  await openFeature(page);
  await expect(page.getByTestId("feature-limit-notice")).toHaveCount(0);

  // Far enough ahead to be another day wherever the test runs.
  const resetAt = new Date(Date.now() + 30 * 3_600_000);
  const time = new Intl.DateTimeFormat("es", {
    hour: "2-digit",
    minute: "2-digit",
  }).format(resetAt);
  await controlPost("/__control/waiting", { waitingFor: "agent" });
  await controlPost("/__control/limit-wait", {
    limitWait: { provider: "claude", resetAt: resetAt.toISOString() },
  });
  const notice = page.getByTestId("feature-limit-notice");
  await expect(notice).toBeVisible();
  await expect(notice).toContainText("Claude llegó a su límite de uso");
  await expect(notice).toContainText(`a las ${time}`);
  await expect(notice).toContainText(" el ");
  await expect(notice).toContainText("Kern sigue solo");
  await expect(notice).toContainText("cambiá el modelo de una subtask");
  await expect(page.getByTestId("feature-limit-badge")).toBeVisible();
  // The limit explains the wait better than the queue: only one notice.
  await expect(page.getByTestId("feature-queue-notice")).toHaveCount(0);
  await expect(page.getByTestId("feature-queued")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);

  await controlPost("/__control/limit-wait", { limitWait: null });
  await expect(notice).toHaveCount(0);
  await expect(page.getByTestId("feature-limit-badge")).toHaveCount(0);
  await expect(page.getByTestId("feature-queue-notice")).toBeVisible();
});

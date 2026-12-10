import { expect, type Page, test } from "@playwright/test";
import { controlPost, controlRequests } from "./double-control.ts";

const PROVIDER = {
  id: "codex",
  name: "Codex",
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
  models: [{ id: "gpt", name: "GPT", isDefault: true, efforts: [] }],
  checkedAt: "2026-01-01T00:00:00Z",
};

test.beforeEach(async () => {
  await controlPost("/__control/reset");
  await controlPost("/__control/providers", { providers: [PROVIDER] });
});

async function openSession(page: Page, request: string): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog.getByTestId("project-add-folder").click();
  const folder = page.getByRole("dialog", { name: "Elegir una carpeta" });
  await folder.getByRole("textbox").fill("/tmp/api");
  await folder.getByRole("button", { name: "Usar carpeta" }).click();
  await dialog.getByTestId("project-save").click();
  await page.getByTestId("project-new-thread").click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill(request);
  await composer.press("Enter");
}

async function openPlan(page: Page) {
  await openSession(page, "Quiero varias tasks de reportes");
  await page.getByTestId("backlog-card").getByTestId("plan-open").click();
  return page.getByTestId("plan-panel").getByTestId("plan-view");
}

test("each step has editable rules that apply to this feature only @AC-2", async ({
  page,
}) => {
  const plan = await openPlan(page);
  await plan
    .locator('[data-testid="plan-summary-step"][data-step-id="developer"]')
    .getByRole("button")
    .click();
  const developer = plan.locator(
    '[data-testid="plan-step-rules"][data-step-id="developer"]',
  );
  for (const rule of ["Commits en inglés", "Tests primero"]) {
    await developer.getByTestId("step-rule-new").fill(rule);
    await developer.getByTestId("step-rule-new").press("Enter");
  }
  await developer.getByTestId("plan-step-rules-save").click();

  await expect
    .poll(async () =>
      (await controlRequests()).filter(
        (req) => req.method === "thread.plan_rules",
      ),
    )
    .toHaveLength(1);
  const sent = (await controlRequests()).filter(
    (req) => req.method === "thread.plan_rules",
  );
  expect(sent[0]?.params).toMatchObject({
    step: "developer",
    rules: ["Commits en inglés", "Tests primero"],
  });
  // Nothing was written to the project by editing the plan.
  expect(
    (await controlRequests()).some((req) => req.method === "project.update"),
  ).toBe(false);
});

test("the plan offers to save its rules in the project and keeps the guarantees fixed @AC-2 @AC-3", async ({
  page,
}) => {
  const plan = await openPlan(page);
  await plan
    .getByTestId("plan-summary-step")
    .first()
    .getByRole("button")
    .click();
  const rules = plan.getByTestId("plan-step-rules");
  // The guarantees are text: no field turns them off.
  await expect(rules.getByTestId("plan-guarantees")).toContainText(
    "garantías de Kern son fijas",
  );
  await expect(
    rules.getByTestId("plan-guarantees").locator("input, textarea"),
  ).toHaveCount(0);

  await plan.getByTestId("plan-save-workflow").click();
  await expect(plan.getByTestId("plan-save-workflow-done")).toBeVisible();
  expect(
    (await controlRequests()).some(
      (req) => req.method === "thread.plan_save_workflow",
    ),
  ).toBe(true);
});

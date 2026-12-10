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
  // Creating a project does not open a session: start one in it.
  await page.getByRole("button", { name: "Nueva sesión en Tienda" }).click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill(request);
  await composer.press("Enter");
}

/** Opens one agent of the plan in the chat; it shows in the side panel. */
async function openAgent(page: Page, step?: string) {
  await openSession(page, "Quiero varias tasks de reportes");
  // The agents are in the workflow's own card, apart from the plans.
  const agents = page
    .getByTestId("workflow-card")
    .getByTestId("plan-summary-step");
  const agent =
    step === undefined
      ? agents.first()
      : agents.and(page.locator(`[data-step-id="${step}"]`));
  await agent.getByRole("button").click();
  return page.getByTestId("session-panel").getByTestId("agent-panel");
}

test("each step has editable rules that apply to this feature only @AC-2", async ({
  page,
}) => {
  const developer = await openAgent(page, "developer");
  await expect(developer).toHaveAttribute("data-step-id", "developer");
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
  const plan = await openAgent(page, "developer");
  // The guarantees are text: no field turns them off.
  await expect(plan.getByTestId("plan-guarantees")).toContainText(
    "garantías de Kern son fijas",
  );
  await expect(
    plan.getByTestId("plan-guarantees").locator("input, textarea"),
  ).toHaveCount(0);

  await plan.getByTestId("plan-save-workflow").click();
  await expect(plan.getByTestId("plan-save-workflow-done")).toBeVisible();
  expect(
    (await controlRequests()).some(
      (req) => req.method === "thread.plan_save_workflow",
    ),
  ).toBe(true);
});

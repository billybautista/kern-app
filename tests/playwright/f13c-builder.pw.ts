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

async function controlRequests(): Promise<
  Array<{ method: string; params: unknown }>
> {
  const response = await fetch(`${controlUrl()}/__control/requests`);
  if (!response.ok) {
    throw new Error(`control GET requests failed with ${response.status}`);
  }
  const data = (await response.json()) as {
    requests: Array<{ method: string; params: unknown }>;
  };
  return data.requests;
}

async function createBuilderFeature(
  page: Page,
  title: string,
  description: string,
): Promise<string> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-chat").click();
  await expect(page.getByTestId("composer-chat-textarea")).toBeVisible({
    timeout: 15_000,
  });

  await page.getByRole("tab", { name: "Builder" }).click();
  await page.getByRole("textbox", { name: "Nombre de la feature" }).fill(title);
  await page.getByTestId("composer-builder-description").fill(description);
  await page.getByTestId("composer-builder-submit").click();

  const focus = page.getByTestId("feature-focus");
  await expect(focus).toBeVisible({ timeout: 15_000 });
  const featureId = await focus.getAttribute("data-feature-id");
  if (featureId === null || featureId.length === 0) {
    throw new Error("feature-focus is missing data-feature-id");
  }
  return featureId;
}

async function stepIds(page: Page): Promise<string[]> {
  return page
    .getByTestId("workflow-step")
    .evaluateAll((elements) =>
      elements.map((element) => element.getAttribute("data-step-id") ?? ""),
    );
}

test("creates a feature from Builder, approves the Setter brief, saves a template and starts the workflow against real kernd @AC-1 @AC-3 @AC-4 @AC-9 @REAL-KERND", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-chat").click();
  const chat = page.getByTestId("composer-chat-textarea");
  await expect(chat).toBeVisible({ timeout: 15_000 });
  await chat.fill("Borrador de chat");

  await page.getByRole("tab", { name: "Builder" }).click();
  await page.getByRole("tab", { name: "Chat" }).click();
  await expect(chat).toHaveValue("Borrador de chat");
  await page.getByRole("tab", { name: "Builder" }).click();

  await page
    .getByRole("textbox", { name: "Nombre de la feature" })
    .fill("Buscador UI");

  await page.getByTestId("composer-file-input").setInputFiles({
    name: "notas.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("contexto adjunto"),
  });
  await expect(page.getByTestId("composer-attachment")).toHaveCount(1);

  const description = page.getByTestId("composer-builder-description");
  await description.fill("@src/lib.ts");
  await description.press("Enter");
  await expect(page.getByTestId("composer-attachment")).toHaveCount(2);

  await description.fill("/paleta");
  await expect(
    page.getByRole("listbox", { name: "Comandos disponibles" }),
  ).toBeVisible();
  await description.press("Escape");
  await expect(
    page.getByRole("listbox", { name: "Comandos disponibles" }),
  ).toHaveCount(0);

  await description.fill("Detalle suficiente para crear la feature");
  await page.getByTestId("composer-builder-submit").click();

  const focus = page.getByTestId("feature-focus");
  await expect(focus).toBeVisible({ timeout: 15_000 });
  await expect(
    page.getByRole("heading", { name: "Buscador UI" }),
  ).toBeVisible();
  await expect(page.getByTestId("setter-review")).toBeVisible();
  await expect(page.getByTestId("setter-stream")).toBeVisible();

  // Wait for real kernd + fake claude Setter to persist brief v1.
  const brief = page.getByTestId("setter-brief");
  await expect(brief).toBeVisible({ timeout: 20_000 });
  await expect(brief).toHaveAttribute("data-brief-version", "1");
  await expect(brief).toContainText("Contiene el código base");
  await expect(brief).toContainText("AC-1");

  const ready = page.getByTestId("setter-ready");
  await expect(ready).toBeEnabled({ timeout: 10_000 });
  await ready.click();
  await expect(page.getByTestId("setter-approved")).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByTestId("workflow-editor")).toBeVisible();
  await expect(page.getByTestId("workflow-steps")).toBeVisible({
    timeout: 15_000,
  });

  // Save as template through the real Radix Dialog (@AC-4 @AC-9).
  const saveButton = page.getByTestId("workflow-save");
  await expect(saveButton).toBeEnabled({ timeout: 15_000 });
  await saveButton.click();
  const dialog = page.getByTestId("workflow-save-dialog");
  await expect(dialog).toBeVisible();

  const fileNameInput = dialog.getByRole("textbox", {
    name: "Nombre del archivo",
  });
  await fileNameInput.fill("bad name");
  await dialog.getByRole("button", { name: "Guardar" }).click();
  await expect(dialog.getByRole("alert")).toContainText("letras");

  await fileNameInput.fill("mi-plantilla-ui");
  await dialog.getByRole("button", { name: "Guardar" }).click();
  await expect(dialog).toBeHidden({ timeout: 15_000 });

  await page.getByRole("combobox", { name: "Plantilla" }).click();
  const savedOption = page.getByRole("option", { name: /mi-plantilla-ui/ });
  await expect(savedOption).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(savedOption).toBeHidden();

  // Duplicate template name is rejected without overwriting (@AC-9).
  await saveButton.click();
  await expect(dialog).toBeVisible();
  await fileNameInput.fill("mi-plantilla-ui");
  await dialog.getByRole("button", { name: "Guardar" }).click();
  await expect(dialog.getByRole("alert")).toContainText(
    "Ya existe una plantilla",
    { timeout: 15_000 },
  );
  await dialog.getByRole("button", { name: "Cancelar" }).click();
  await expect(dialog).toBeHidden();

  // Execute workflow against real kernd (apply_workflow + start) (@AC-3).
  const executeButton = page.getByTestId("workflow-execute");
  await expect(executeButton).toBeEnabled({ timeout: 15_000 });
  await executeButton.click();
  await expect(page.getByTestId("workflow-started")).toBeVisible({
    timeout: 20_000,
  });
});

test("reviews Setter brief, answers question, adjusts with diff, manages repo checklist and approves @AC-2 @AC-7 @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/reset", { scenario: "setter" });
  await createBuilderFeature(page, "Buscador Setter", "Detalle del brief");

  const brief = page.getByTestId("setter-brief");
  await expect(brief).toBeVisible({ timeout: 15_000 });
  await expect(brief).toHaveAttribute("data-brief-version", "1");
  await expect(brief).toContainText("Contiene el renderer");
  await expect(brief).toContainText("Comparte el cliente");
  await expect(brief).toContainText("Crear feature");
  await expect(brief).toContainText("Conexión caída");
  await expect(brief).toContainText("AC-1");

  const ready = page.getByTestId("setter-ready");
  await expect(ready).toBeDisabled();

  // Answer blocking Setter question -> produces version 2 with diff.
  await page
    .getByRole("textbox", { name: "¿Alcanza un repo?" })
    .fill("Sí, app y web");
  await page.getByRole("button", { name: "Responder" }).click();

  await expect(brief).toHaveAttribute("data-brief-version", "2", {
    timeout: 15_000,
  });
  await expect(page.getByTestId("setter-diff")).toContainText(
    "El usuario revisa el brief antes de aprobar.",
  );

  // Viewing historical version disables Listo; returning restores current version.
  await page.getByTestId("setter-version-1").click();
  await expect(ready).toBeDisabled();
  await page.getByRole("button", { name: "Versión vigente" }).click();
  await expect(brief).toHaveAttribute("data-brief-version", "2");

  // Uncheck repo `web` -> pending confirmation, then flushed to version 3.
  await page.getByRole("checkbox", { name: "web" }).uncheck();
  await expect(brief).toContainText("pendiente de confirmar");
  await controlPost("/__control/flush-brief");
  await expect(brief).toHaveAttribute("data-brief-version", "3", {
    timeout: 15_000,
  });
  await expect(brief).not.toContainText("pendiente de confirmar");
  await expect(page.getByRole("checkbox", { name: "web" })).not.toBeChecked();

  // Attempting to uncheck the last repo is blocked locally.
  await page.getByRole("checkbox", { name: "app" }).click();
  await expect(page.getByRole("alert")).toContainText(
    "al menos un repositorio",
  );
  await expect(page.getByRole("checkbox", { name: "app" })).toBeChecked();

  // Re-checking `web` when Setter confirms only `app` surfaces mismatch notice.
  await page.getByRole("checkbox", { name: "web" }).check();
  await expect(brief).toContainText("pendiente de confirmar");
  await controlPost("/__control/flush-brief");
  const mismatch = page.getByTestId("setter-repo-mismatch");
  await expect(mismatch).toBeVisible({ timeout: 15_000 });
  await expect(mismatch).toContainText("web");
  await expect(ready).toBeDisabled();
  await page.getByRole("button", { name: "Revisé la diferencia" }).click();
  await expect(mismatch).toBeHidden();

  // Send manual adjustment -> version 5 with diff, then approve.
  await page.getByTestId("setter-adjust-input").fill("Acotá el resumen");
  await page.getByRole("button", { name: "Ajustar" }).click();
  await expect(brief).toHaveAttribute("data-brief-version", "5", {
    timeout: 15_000,
  });
  await expect(page.getByTestId("setter-diff")).toContainText(
    "Resumen acotado.",
  );

  await expect(ready).toBeEnabled();
  await ready.click();
  await expect(page.getByTestId("setter-approved")).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByTestId("workflow-editor")).toBeVisible();

  const recorded = await controlRequests();
  expect(recorded.some((req) => req.method === "task.respond")).toBe(true);
  expect(recorded.some((req) => req.method === "feature.brief_message")).toBe(
    true,
  );
  expect(recorded.some((req) => req.method === "feature.brief_approve")).toBe(
    true,
  );
});

test("streams Setter deltas live, recovers brief on reconnect and keeps editor draft mounted @AC-6 @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/reset", { scenario: "stream" });
  const featureId = await createBuilderFeature(
    page,
    "Buscador Stream",
    "Detalle del stream",
  );

  const stream = page.getByTestId("setter-stream");
  await expect(stream).toContainText("preparando el brief");

  await controlPost("/__control/emit", {
    method: "feature.event",
    params: {
      featureId: "feat-other",
      kind: "agent_event",
      payload: { type: "message_delta", text: "AJENO" },
    },
  });
  await controlPost("/__control/emit", {
    method: "feature.event",
    params: {
      featureId,
      kind: "agent_event",
      payload: { type: "message_delta", text: "Analizando " },
    },
  });
  await controlPost("/__control/emit", {
    method: "feature.event",
    params: {
      featureId,
      kind: "agent_event",
      payload: { type: "message_delta", text: "repositorio" },
    },
  });

  await expect(stream).toContainText("Analizando repositorio", {
    timeout: 10_000,
  });
  await expect(stream).not.toContainText("AJENO");

  // Persist brief v1 + question on server, then drop the real WebSocket.
  await controlPost("/__control/update", {
    featureId,
    publishBriefWithQuestion: true,
  });
  await controlPost("/__control/drop-ws");

  const brief = page.getByTestId("setter-brief");
  await expect(brief).toBeVisible({ timeout: 15_000 });
  await expect(brief).toHaveAttribute("data-brief-version", "1");
  await expect(stream).not.toContainText("Analizando repositorio");
  await expect(
    page.getByRole("textbox", { name: "¿Alcanza un repo?" }),
  ).toBeVisible();

  // Approve brief on server and reconnect so WorkflowEditor opens, then prove
  // a reconnect keeps WorkflowEditor, draft edits, and open save dialog intact.
  await controlPost("/__control/update", { featureId, approveBrief: true });
  await controlPost("/__control/drop-ws");
  await expect(page.getByTestId("workflow-steps")).toBeVisible({
    timeout: 15_000,
  });

  const agentPanel = page.getByTestId("workflow-agent-panel");
  const nameInput = agentPanel.getByRole("textbox", { name: "Nombre" });
  await nameInput.fill("Setter en borrador");
  const saveButton = page.getByTestId("workflow-save");
  await expect(saveButton).toBeEnabled({ timeout: 10_000 });
  await saveButton.click();
  const dialog = page.getByTestId("workflow-save-dialog");
  await expect(dialog).toBeVisible();

  const getsBeforeDrop = (await controlRequests()).filter(
    (req) => req.method === "feature.get",
  ).length;
  await controlPost("/__control/drop-ws");
  await expect
    .poll(
      async () =>
        (await controlRequests()).filter((req) => req.method === "feature.get")
          .length,
      { timeout: 15_000 },
    )
    .toBeGreaterThan(getsBeforeDrop);
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Cancelar" }).click();
  await expect(dialog).toBeHidden();
  await expect(nameInput).toHaveValue("Setter en borrador");
});

test("reorders workflow steps via drag-and-drop, handles unavailable provider, blocks invalid draft and executes @AC-3 @AC-8 @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/reset", { scenario: "editor" });
  await createBuilderFeature(page, "Buscador Editor", "Detalle del editor");

  await expect(page.getByTestId("workflow-steps")).toBeVisible({
    timeout: 15_000,
  });

  // Kern guarantees are always visible and non-editable.
  const guarantees = page.getByTestId("workflow-guarantees");
  await expect(guarantees).toBeVisible();
  await expect(guarantees).toContainText("Aislamiento en worktree");
  await expect(guarantees.getByTestId("kern-guarantee")).toHaveCount(10);
  await expect(guarantees.locator("input, textarea, button")).toHaveCount(0);

  // Protected steps cannot be removed or disabled.
  await expect(
    page.getByRole("button", { name: "Quitar setter" }),
  ).toBeDisabled();
  await expect(
    page.getByRole("checkbox", { name: "Aprobación activa brief_approval" }),
  ).toBeDisabled();

  // Add steps via Radix Select.
  await page.getByRole("combobox", { name: "Agregar paso" }).click();
  await page.getByRole("option", { name: "Kern checks" }).click();
  await expect
    .poll(() => stepIds(page))
    .toEqual(["setter", "brief_approval", "researcher", "checks"]);

  await page.getByRole("combobox", { name: "Agregar paso" }).click();
  await page.getByRole("option", { name: "Aprobación plan" }).click();
  await expect
    .poll(() => stepIds(page))
    .toEqual([
      "setter",
      "brief_approval",
      "researcher",
      "checks",
      "approval_plan",
    ]);

  // Toggle approval step off and back on, then remove it.
  const planApproval = page.getByRole("checkbox", {
    name: "Aprobación activa approval_plan",
  });
  await expect(planApproval).toBeChecked();
  await planApproval.uncheck();
  await expect(planApproval).not.toBeChecked();
  await planApproval.check();
  await page.getByRole("button", { name: "Quitar approval_plan" }).click();
  await expect
    .poll(() => stepIds(page))
    .toEqual(["setter", "brief_approval", "researcher", "checks"]);

  // Reorder with real HTML5 drag-and-drop and verify result.
  const checksStep = page.locator('[data-step-id="checks"]');
  const researcherStep = page.locator('[data-step-id="researcher"]');
  await checksStep.dragTo(researcherStep, {
    sourcePosition: { x: 16, y: 16 },
    targetPosition: { x: 16, y: 16 },
  });
  await expect
    .poll(() => stepIds(page))
    .toEqual(["setter", "brief_approval", "checks", "researcher"]);

  // Move back with button and remove checks.
  await page.getByRole("button", { name: "Bajar checks" }).click();
  await expect
    .poll(() => stepIds(page))
    .toEqual(["setter", "brief_approval", "researcher", "checks"]);
  await page.getByRole("button", { name: "Quitar checks" }).click();
  await expect
    .poll(() => stepIds(page))
    .toEqual(["setter", "brief_approval", "researcher"]);

  // AgentPanel with unavailable provider `claude` when only `codex` is installed.
  await page.locator('[data-step-id="setter"]').click();
  const panel = page.getByTestId("workflow-agent-panel");
  const providerSelect = panel.getByRole("combobox", { name: "IA" });
  const modelSelect = panel.getByRole("combobox", { name: "Modelo" });
  await expect(providerSelect).toContainText("claude (no disponible)");
  await expect(providerSelect).not.toContainText("Codex");
  await expect(modelSelect).toBeDisabled();

  await providerSelect.click();
  await expect(
    page.getByRole("option", { name: "claude (no disponible)" }),
  ).toHaveAttribute("aria-disabled", "true");
  await page.getByRole("option", { name: "Codex" }).click();
  await expect(providerSelect).toContainText("Codex");
  await expect(modelSelect).toBeEnabled();
  await modelSelect.click();
  const gptFastOption = page.getByRole("option", { name: "GPT Fast" });
  await expect(gptFastOption).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(gptFastOption).toBeHidden();

  // Edit researcher agent (provider, model, responsibility, rule, read-only lock).
  await researcherStep.click();
  await providerSelect.click();
  await page.getByRole("option", { name: "Codex" }).click();
  await modelSelect.click();
  await page.getByRole("option", { name: "GPT Fast" }).click();
  await expect(
    panel.getByRole("combobox", { name: "Permisos" }),
  ).toBeDisabled();
  await panel
    .getByRole("textbox", { name: "Responsabilidad" })
    .fill("Revisar el alcance.");
  await panel.getByRole("button", { name: "Agregar regla" }).click();
  await panel.getByRole("textbox", { name: "Regla 1" }).fill("Sin cambios.");

  // Invalid failure rule disables Ejecutar and shows live validation error.
  await page
    .getByRole("checkbox", { name: "Regla de fallo de researcher" })
    .check();
  const cyclesInput = page.getByRole("textbox", { name: "Ciclos máximos" });
  await cyclesInput.fill("0");
  await expect(page.getByTestId("workflow-errors")).toContainText(
    "ciclo inválido",
    { timeout: 10_000 },
  );
  const executeButton = page.getByTestId("workflow-execute");
  await expect(executeButton).toBeDisabled();

  // Fixing the error re-enables Ejecutar and executes the workflow.
  await cyclesInput.fill("2");
  await expect(page.getByTestId("workflow-errors")).toHaveCount(0, {
    timeout: 10_000,
  });
  await expect(executeButton).toBeEnabled({ timeout: 10_000 });
  await executeButton.click();
  await expect(page.getByTestId("workflow-started")).toBeVisible({
    timeout: 15_000,
  });

  const recorded = await controlRequests();
  const applyIndex = recorded.findIndex(
    (req) => req.method === "feature.apply_workflow",
  );
  const startIndex = recorded.findIndex(
    (req) => req.method === "feature.start",
  );
  expect(applyIndex).toBeGreaterThan(-1);
  expect(startIndex).toBeGreaterThan(applyIndex);
});

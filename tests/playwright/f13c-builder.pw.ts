import { expect, type Page, test } from "@playwright/test";
import { createTaskFromComposer } from "./double-control.ts";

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

async function createTask(
  page: Page,
  title: string,
  description: string,
): Promise<string> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-home").click();
  await page
    .getByTestId("composer-chat-textarea")
    .fill(`${title}\n${description}`);
  await createTaskFromComposer(page);

  const focus = page.getByTestId("feature-focus");
  await expect(focus).toBeVisible({ timeout: 15_000 });
  const featureId = await focus.getAttribute("data-feature-id");
  if (featureId === null || featureId.length === 0) {
    throw new Error("feature-focus is missing data-feature-id");
  }
  return featureId;
}

test("creates a task from the composer, approves the Setter brief, saves a template and starts the workflow against real kernd @AC-1 @AC-3 @AC-4 @AC-9 @REAL-KERND", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-home").click();
  const description = page.getByTestId("composer-chat-textarea");
  await expect(description).toBeVisible({ timeout: 15_000 });

  await page.getByTestId("composer-file-input").setInputFiles({
    name: "notas.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("contexto adjunto"),
  });
  await expect(page.getByTestId("composer-attachment")).toHaveCount(1);

  await description.fill("/paleta");
  await expect(
    page.getByRole("listbox", { name: "Comandos disponibles" }),
  ).toBeVisible();
  await description.press("Escape");
  await expect(
    page.getByRole("listbox", { name: "Comandos disponibles" }),
  ).toHaveCount(0);

  await description.fill("Buscador UI\nDetalle suficiente, ver @src/lib.ts");
  await createTaskFromComposer(page);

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
  // The workflow is not edited per task: the task only offers to start with
  // the project's (@AC-3).
  await expect(page.getByTestId("workflow-editor")).toHaveCount(0);
  const start = page.getByTestId("feature-start");
  await expect(start).toBeEnabled({ timeout: 15_000 });
  await start.click();
  await expect(page.getByTestId("feature-start-panel")).toBeHidden({
    timeout: 20_000,
  });
});

test("reviews Setter brief, answers question, adjusts with diff, manages repo checklist and approves @AC-2 @AC-7 @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/reset", { scenario: "setter" });
  await createTask(page, "Buscador Setter", "Detalle del brief");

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
  await page.getByTestId("setter-history").locator("> summary").click();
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
  await expect(page.getByTestId("feature-start-panel")).toBeVisible();

  const recorded = await controlRequests();
  expect(recorded.some((req) => req.method === "task.respond")).toBe(true);
  expect(recorded.some((req) => req.method === "feature.brief_message")).toBe(
    true,
  );
  expect(recorded.some((req) => req.method === "feature.brief_approve")).toBe(
    true,
  );
});

test("streams Setter deltas live, recovers brief on reconnect and offers to start afterwards @AC-6 @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/reset", { scenario: "stream" });
  const featureId = await createTask(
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

  // Approve brief on server and reconnect: the task offers to start with the
  // project workflow and never shows an editor of its own.
  await controlPost("/__control/update", { featureId, approveBrief: true });
  await controlPost("/__control/drop-ws");
  await expect(page.getByTestId("feature-start-panel")).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByTestId("workflow-editor")).toHaveCount(0);
});

test("a task starts with the project workflow and never sends its own @AC-3 @AC-8 @WS-DOUBLE", async ({
  page,
}) => {
  await controlPost("/__control/reset", { scenario: "editor" });
  await createTask(page, "Buscador Editor", "Detalle del editor");

  await expect(page.getByTestId("feature-start-panel")).toBeVisible({
    timeout: 15_000,
  });
  // The workflow is how the project works: no editor, no template picker and
  // no Ejecutar inside the task.
  await expect(page.getByTestId("workflow-editor")).toHaveCount(0);
  await expect(page.getByTestId("workflow-execute")).toHaveCount(0);
  await expect(page.getByTestId("workflow-save")).toHaveCount(0);

  await page.getByTestId("feature-start").click();
  await expect(page.getByTestId("feature-start-panel")).toBeHidden({
    timeout: 15_000,
  });

  const recorded = await controlRequests();
  expect(recorded.some((req) => req.method === "feature.start")).toBe(true);
  expect(recorded.some((req) => req.method === "feature.apply_workflow")).toBe(
    false,
  );
});

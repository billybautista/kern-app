import { expect, type Page, test } from "@playwright/test";
import { controlPost, openFeature } from "./double-control.ts";

const PROVIDER = {
  id: "antigravity",
  name: "Antigravity",
  installed: true,
  version: "1.0.0",
  authenticated: "unknown",
  statusNote: null,
  capabilities: {
    liveSession: true,
    resume: true,
    structuredOutput: true,
    steer: false,
    interrupt: true,
    interactivePermissions: true,
    tokenUsage: false,
    cost: false,
  },
  models: [],
  checkedAt: "2026-01-01T00:00:00Z",
};

type Owner = { chatId: string } | { featureId: string };

async function notify(method: string, params: object): Promise<void> {
  await controlPost("/__control/notify", { method, params });
}

function clock(owner: Owner, turnId: string, change: object) {
  return {
    ...owner,
    turnId,
    startedAt: "2026-01-01T00:00:00Z",
    lastEventAt: "2026-01-01T00:00:00Z",
    elapsedSeconds: 0,
    idleSeconds: 0,
    state: "running",
    ...change,
  };
}

/** The events of one turn, in the shape each topic uses on the wire. */
function sender(owner: Owner, turnId: string) {
  return (event: Record<string, unknown>) =>
    "chatId" in owner
      ? notify("chat.event", { ...owner, turnId, event })
      : notify("feature.event", {
          ...owner,
          turnId,
          kind: "agent_event",
          payload: Object.fromEntries(
            Object.entries(event).map(([key, value]) => [
              key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`),
              value,
            ]),
          ),
        });
}

async function followTurn(page: Page, owner: Owner): Promise<void> {
  const indicator = page.getByTestId("turn-indicator");
  const emit = sender(owner, "turn-1");

  // Working, with the time of the daemon, before the first fragment.
  await notify("turn.activity", clock(owner, "turn-1", { elapsedSeconds: 7 }));
  await expect(indicator).toHaveText("Trabajando · 7 s");

  await emit({ type: "reasoning_delta", text: "Reviso el buscador." });
  const reasoning = page.getByTestId("reasoning-summary");
  await expect(reasoning).not.toHaveAttribute("open", "");
  await reasoning.locator("summary").click();
  await expect(reasoning).toContainText("Reviso el buscador.");

  await emit({ type: "message_delta", text: "Estoy leyendo el código." });
  await emit({
    type: "tool_started",
    callId: "cmd",
    name: "shell",
    input: "ls",
  });
  await emit({
    type: "command_output_delta",
    callId: "cmd",
    text: "search.ts",
  });
  await emit({ type: "file_changed", path: "src/search.ts", kind: "modified" });
  await emit({
    type: "plan_updated",
    entries: [{ text: "Leer el buscador", status: "in_progress" }],
  });

  const detail = page.getByTestId("activity-detail");
  await detail.locator("> summary").click();
  await expect(page.getByTestId("chat-streaming-draft")).toContainText(
    "Estoy leyendo el código.",
  );
  await detail.getByRole("button", { name: /shell/ }).click();
  await expect(detail).toContainText("search.ts");
  await expect(detail).toContainText("src/search.ts");
  await expect(page.getByTestId("turn-plan")).toContainText("Leer el buscador");

  // Another turn changes nothing.
  const other = sender(owner, "turn-9");
  await other({ type: "message_delta", text: "INTRUSO" });
  await notify("turn.activity", clock(owner, "turn-9", { elapsedSeconds: 99 }));

  await notify(
    "turn.idle",
    clock(owner, "turn-1", { elapsedSeconds: 130, idleSeconds: 120 }),
  );
  await expect(indicator).toHaveText("Sin actividad hace 2 min 0 s");
  await expect(page.getByText("INTRUSO")).toHaveCount(0);

  await notify(
    "turn.activity",
    clock(owner, "turn-1", { elapsedSeconds: 131 }),
  );
  await expect(indicator).toHaveText("Trabajando · 2 min 11 s");

  await notify(
    "turn.activity",
    clock(owner, "turn-1", { elapsedSeconds: 132, state: "finished" }),
  );
  await expect(indicator).toHaveCount(0);
}

test.beforeEach(async () => {
  await controlPost("/__control/reset");
});

test("follows the activity of a chat turn @AC-7-chat", async ({ page }) => {
  await controlPost("/__control/providers", { providers: [PROVIDER] });
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByTestId("project-start-several").click();
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog.getByTestId("project-save").click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Mirá el buscador");
  await composer.press("Enter");
  await expect(page.getByTestId("chat-message-row")).toContainText(
    "Mirá el buscador",
  );
  await expect(composer).toHaveValue("");

  // The first session the double creates.
  await followTurn(page, { chatId: "chat-2" });
});

test("follows the activity of a feature turn @AC-7-feature", async ({
  page,
}) => {
  await openFeature(page);
  await followTurn(page, { featureId: "feat-1" });
});

import { expect, type Page } from "@playwright/test";

function controlUrl(): string {
  const url = process.env.CONTROL_URL;
  if (url === undefined || url.length === 0) {
    throw new Error("CONTROL_URL environment variable is required");
  }
  return url;
}

export async function controlPost(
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

export async function controlRequests(): Promise<
  Array<{ method: string; params: Record<string, unknown> }>
> {
  const response = await fetch(`${controlUrl()}/__control/requests`);
  const body = (await response.json()) as {
    requests: Array<{ method: string; params: Record<string, unknown> }>;
  };
  return body.requests;
}

export async function openFeature(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("feature-row").click();
  await expect(page.getByTestId("feature-follow")).toBeVisible({
    timeout: 15_000,
  });
  await openSteps(page);
}

/**
 * The task no longer shows the workflow timeline: subtasks are always visible
 * and the state is one label. Kept so callers need not change.
 */
export async function openSteps(page: Page): Promise<void> {
  await expect(page.getByTestId("feature-follow")).toBeVisible();
}

/**
 * Creates a task from the composer. With a chat the button is hidden, so this
 * uses Ctrl+Enter, and retries until the composer accepts it (it ignores the
 * shortcut while the session is still settling, as the disabled button did).
 */
export async function createTaskFromComposer(
  page: Page,
  /** What shows the task was created; by default, the draft is gone. */
  done?: () => Promise<void>,
): Promise<void> {
  const composer = page.getByTestId("composer-chat-textarea");
  await expect(async () => {
    await composer.press("Control+Enter");
    if (done !== undefined) {
      await done();
    } else {
      await expect(composer).toHaveValue("", { timeout: 800 });
    }
  }).toPass({ timeout: 15_000 });
}

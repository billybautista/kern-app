import { expect, test } from "@playwright/test";

test("streams deltas, approves permission, steers active turn, and interrupts turn @AC-1", async ({
  page,
}) => {
  await page.goto("/");

  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-chat").click();

  const composerInput = page.getByTestId("composer-chat-textarea");
  await expect(composerInput).toBeVisible({ timeout: 15_000 });

  // Select repository and write_checkout permission so Codex turn runs in the repo.
  const repoSelect = page.getByRole("combobox", { name: "Repositorio" });
  await repoSelect.click();
  await page.getByRole("option", { name: "sample-repo" }).click();

  const permissionSelect = page.getByRole("combobox", { name: "Permisos" });
  await permissionSelect.click();
  await page.getByRole("option", { name: "Escribir en checkout" }).click();

  // 1. Turn with interactive permission approval (SCENARIO_APPROVAL_CMD).
  await composerInput.fill("Run SCENARIO_APPROVAL_CMD");
  await composerInput.press("Enter");

  const permissionCard = page.getByTestId("chat-permission-card").first();
  await expect(permissionCard).toBeVisible({ timeout: 15_000 });

  await permissionCard.getByRole("button", { name: "Aprobar" }).click();
  await expect(permissionCard).toContainText("Aprobado", { timeout: 10_000 });
  await expect(page.getByText("Command approved and ran")).toBeVisible({
    timeout: 15_000,
  });

  // Wait for turn to settle back to idle before starting SCENARIO_STEER.
  await expect(page.getByTestId("chat-status-badge")).toContainText("Listo", {
    timeout: 10_000,
  });

  // 2. Turn with visible live delta and steer (SCENARIO_STEER).
  const activeInput = page.getByTestId("composer-chat-textarea");
  await activeInput.fill("Run SCENARIO_STEER");
  await activeInput.press("Enter");

  // Verify delta is visible while the turn is still running.
  const streamingDraft = page.getByTestId("chat-streaming-draft");
  await expect(streamingDraft).toContainText("Working...", { timeout: 10_000 });

  // Send steer instruction while the agent is working.
  await activeInput.fill("Focus on edge cases");
  await activeInput.press("Enter");

  await expect(page.getByText("Working... Steer applied.")).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByTestId("chat-status-badge")).toContainText("Listo", {
    timeout: 10_000,
  });

  // 3. Turn interrupted with Frenar and subsequent send (SCENARIO_INTERRUPT).
  await activeInput.fill("Run SCENARIO_INTERRUPT");
  await activeInput.press("Enter");

  // kernd's stream redactor holds back the tail of a delta until the next
  // event (a secret may be split across chunks), so only the start is shown
  // while the turn waits to be stopped.
  await expect(streamingDraft).toContainText("Running long", {
    timeout: 10_000,
  });

  const stopButton = page.getByRole("button", { name: "Frenar" });
  await expect(stopButton).toBeVisible();
  await stopButton.click();

  await expect(page.getByTestId("chat-status-badge")).toContainText("Listo", {
    timeout: 10_000,
  });

  // Confirm the chat accepts another message after stopping.
  await activeInput.fill("Follow-up after stop");
  await activeInput.press("Enter");

  await expect(page.getByText(/Codex turn \d+ pid=/)).toBeVisible({
    timeout: 15_000,
  });
});

interface RecordedLongTask {
  duration: number;
  startTime: number;
  name: string;
}

declare global {
  interface Window {
    __kernLongTasks?: RecordedLongTask[];
    __kernLongTaskSupported?: boolean;
    __kernResetLongTasks?: () => void;
  }
}

test("scrolls through 2,000 persisted messages with preserved scroll anchor, bounded DOM and no long tasks > 50 ms @AC-2 @AC-8", async ({
  page,
  browser,
}) => {
  await page.addInitScript(() => {
    window.__kernLongTasks = [];
    const supported =
      typeof PerformanceObserver !== "undefined" &&
      Array.isArray(PerformanceObserver.supportedEntryTypes) &&
      PerformanceObserver.supportedEntryTypes.includes("longtask");
    window.__kernLongTaskSupported = supported;

    if (supported) {
      const observer = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) {
          window.__kernLongTasks?.push({
            duration: entry.duration,
            startTime: entry.startTime,
            name: entry.name,
          });
        }
      });
      observer.observe({ type: "longtask", buffered: false });
    }

    window.__kernResetLongTasks = () => {
      window.__kernLongTasks = [];
    };
  });

  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });

  // Open the seeded 2,000-message chat from the sidebar.
  const sidebar = page.getByTestId("sidebar");
  const seededChatButton = sidebar
    .getByTestId("sidebar-chat-button")
    .filter({ hasText: "Historial largo 2000" });
  await expect(seededChatButton).toBeVisible({ timeout: 15_000 });
  await seededChatButton.click();

  const scrollContainer = page.getByTestId("chat-scroll-container");
  await expect(scrollContainer).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText(/\[MSG-2000\]/)).toBeVisible({ timeout: 15_000 });

  const longTaskSupported = await page.evaluate(
    () => window.__kernLongTaskSupported === true,
  );
  expect(longTaskSupported).toBe(true);

  // Reset longtask buffer right before starting the scroll & pagination traversal.
  await page.evaluate(() => {
    window.__kernResetLongTasks?.();
  });

  // Verify scroll anchor preservation when prepending the previous page (@AC-8):
  // Scroll near the top of the initial page (seq 1801..2000) without triggering auto-load yet,
  // record the position of an anchor row, load the older page, and confirm the anchor stays put.
  await page.evaluate(() => {
    const container = document.querySelector<HTMLElement>(
      '[data-testid="chat-scroll-container"]',
    );
    if (container) {
      container.scrollTop = 260;
      container.dispatchEvent(new Event("scroll"));
    }
  });
  await page.waitForTimeout(30);

  const anchorBefore = await page.evaluate(() => {
    const container = document.querySelector<HTMLElement>(
      '[data-testid="chat-scroll-container"]',
    );
    const rows = container
      ? Array.from(
          container.querySelectorAll<HTMLElement>(
            '[data-testid="chat-message-row"]',
          ),
        )
      : [];
    const containerRect = container?.getBoundingClientRect();
    const target = rows.find((row) => {
      const rect = row.getBoundingClientRect();
      return (
        containerRect !== undefined &&
        rect.top >= containerRect.top &&
        rect.bottom <= containerRect.bottom
      );
    });
    if (!target || !containerRect) {
      return null;
    }
    return {
      seq: target.getAttribute("data-message-seq"),
      offsetTopInViewport:
        target.getBoundingClientRect().top - containerRect.top,
    };
  });

  expect(anchorBefore).not.toBeNull();
  const loadOlderFirst = page.getByTestId("chat-load-older-button");
  if (await loadOlderFirst.isVisible()) {
    await loadOlderFirst.click();
    await expect(
      page.locator(
        `[data-testid="chat-message-row"][data-message-seq="${anchorBefore?.seq ?? ""}"]`,
      ),
    ).toBeVisible();
    const anchorAfterOffset = await page.evaluate((seq) => {
      const container = document.querySelector<HTMLElement>(
        '[data-testid="chat-scroll-container"]',
      );
      const row = container?.querySelector<HTMLElement>(
        `[data-testid="chat-message-row"][data-message-seq="${seq}"]`,
      );
      if (!container || !row) {
        return null;
      }
      return (
        row.getBoundingClientRect().top - container.getBoundingClientRect().top
      );
    }, anchorBefore?.seq ?? "");
    expect(anchorAfterOffset).not.toBeNull();
    expect(
      Math.abs(
        (anchorAfterOffset ?? 0) - (anchorBefore?.offsetTopInViewport ?? 0),
      ),
    ).toBeLessThan(80);
  }

  let maxMountedRows = 0;

  // Each page is taller than a few viewport steps. Jump to the top so the
  // loader prepends the next page, and wait until the first seq moves.
  for (let pageIndex = 0; pageIndex < 20; pageIndex += 1) {
    const firstSeq = await scrollContainer.getAttribute(
      "data-history-first-seq",
    );
    const mountedNow = await page.evaluate(() => {
      const container = document.querySelector<HTMLElement>(
        '[data-testid="chat-scroll-container"]',
      );
      return (
        container?.querySelectorAll('[data-testid="chat-message-row"]')
          .length ?? 0
      );
    });
    if (mountedNow > maxMountedRows) {
      maxMountedRows = mountedNow;
    }
    if (firstSeq === "1") {
      break;
    }
    await page.evaluate(() => {
      const container = document.querySelector<HTMLElement>(
        '[data-testid="chat-scroll-container"]',
      );
      if (container === null) {
        return;
      }
      container.scrollTop = 0;
      container.dispatchEvent(new Event("scroll"));
    });
    // Scrolling to the top already triggers auto-load and can unmount the
    // button once the earliest page lands; only click it if scrolling alone
    // did not advance the loaded window.
    const advancedByScroll = await expect(scrollContainer)
      .not.toHaveAttribute("data-history-first-seq", firstSeq ?? "", {
        timeout: 2_000,
      })
      .then(() => true)
      .catch(() => false);
    if (!advancedByScroll) {
      const loadOlderBtn = page.getByTestId("chat-load-older-button");
      if (
        (await loadOlderBtn.isVisible().catch(() => false)) &&
        (await loadOlderBtn.isEnabled({ timeout: 500 }).catch(() => false))
      ) {
        await loadOlderBtn.click({ timeout: 2_000 }).catch(() => undefined);
      }
      await expect(scrollContainer).not.toHaveAttribute(
        "data-history-first-seq",
        firstSeq ?? "",
        { timeout: 8_000 },
      );
    }
  }

  await page.evaluate(() => {
    const container = document.querySelector<HTMLElement>(
      '[data-testid="chat-scroll-container"]',
    );
    if (container === null) {
      return;
    }
    container.scrollTop = 0;
    container.dispatchEvent(new Event("scroll"));
  });
  await expect(page.getByText(/\[MSG-0001\]/)).toBeVisible();

  // Walk the loaded height one viewport at a time so virtual rows mount
  // and long tasks are observed, until the newest message is on screen.
  const downward = await page.evaluate(async () => {
    const container = document.querySelector<HTMLElement>(
      '[data-testid="chat-scroll-container"]',
    );
    if (container === null) {
      return { maxMounted: 0, hasLast: false };
    }
    let maxMounted = container.querySelectorAll(
      '[data-testid="chat-message-row"]',
    ).length;
    const step = Math.max(240, container.clientHeight * 0.85);
    let hasLast = false;
    for (let stepIndex = 0; stepIndex < 900; stepIndex += 1) {
      const mounted = container.querySelectorAll(
        '[data-testid="chat-message-row"]',
      ).length;
      if (mounted > maxMounted) {
        maxMounted = mounted;
      }
      hasLast = container.textContent?.includes("[MSG-2000]") ?? false;
      if (hasLast) {
        break;
      }
      const nextTop = Math.min(
        container.scrollHeight,
        container.scrollTop + step,
      );
      if (nextTop === container.scrollTop) {
        break;
      }
      container.scrollTop = nextTop;
      container.dispatchEvent(new Event("scroll"));
      await new Promise<void>((resolve) => {
        requestAnimationFrame(() => {
          resolve();
        });
      });
    }
    return { maxMounted, hasLast };
  });
  if (downward.maxMounted > maxMountedRows) {
    maxMountedRows = downward.maxMounted;
  }
  expect(downward.hasLast).toBe(true);
  await expect(page.getByText(/\[MSG-2000\]/)).toBeVisible();

  expect(maxMountedRows).toBeGreaterThan(0);
  expect(maxMountedRows).toBeLessThanOrEqual(60);

  const recordedLongTasks = await page.evaluate(
    () => window.__kernLongTasks ?? [],
  );
  const overBudget = recordedLongTasks.filter((task) => task.duration > 50);
  const maxDuration = recordedLongTasks.reduce(
    (max, task) => Math.max(max, task.duration),
    0,
  );

  // Record execution environment for AC-2 verification log.
  console.info(
    JSON.stringify({
      criterion: "AC-2",
      platform: process.platform,
      arch: process.arch,
      node: process.version,
      chromium: browser.version(),
      maxMountedRows,
      longTaskCount: recordedLongTasks.length,
      maxLongTaskMs: Number(maxDuration.toFixed(2)),
    }),
  );

  expect(
    overBudget,
    `Expected no longtask > 50ms during 2,000-message scroll, got: ${JSON.stringify(overBudget)}`,
  ).toEqual([]);
});

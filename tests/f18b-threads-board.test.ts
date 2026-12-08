import { afterAll, beforeAll, describe, it } from "vitest";
import { createDoubleUi, probeChromium } from "./double-ui-runner.ts";

const ui = createDoubleUi({ port: 5179, spec: "f18b-threads-board.pw.ts" });

describe("F-18b Threads and board in the app", () => {
  beforeAll(() => ui.start(), 60_000);
  afterAll(() => ui.stop(), 30_000);

  const acceptance: Array<[string, string]> = [
    [
      "creates a project, writes in a thread, creates the task and sees it on the board @AC-1",
      "@AC-1",
    ],
    [
      "a card changes column with kernd notices and cannot be dragged @AC-2",
      "@AC-2",
    ],
    [
      "a decision is answered from the board and from the thread, and leaves both @AC-3",
      "@AC-3",
    ],
  ];

  for (const [title, grep] of acceptance) {
    it(title, async (ctx) => {
      const probe = probeChromium();
      if (!probe.available) {
        console.warn(`[F-18b browser skipped] ${probe.diagnostic}`);
        ctx.skip(probe.diagnostic);
      }
      await ui.runPlaywright(grep);
    }, 170_000);
  }
});

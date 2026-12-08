import { afterAll, beforeAll, describe, it } from "vitest";
import { createDoubleUi, probeChromium } from "./double-ui-runner.ts";

const ui = createDoubleUi({ port: 5177, spec: "f12d-tasks.pw.ts" });

describe("F-12d Tasks and work queue in the app", () => {
  beforeAll(() => ui.start(), 60_000);
  afterAll(() => ui.stop(), 30_000);

  const acceptance: Array<[string, string]> = [
    [
      "tasks and the percentage advance live, and the queue notice appears and goes away @AC-7",
      "@AC-7",
    ],
  ];

  for (const [title, grep] of acceptance) {
    it(title, async (ctx) => {
      const probe = probeChromium();
      if (!probe.available) {
        console.warn(`[F-12d browser skipped] ${probe.diagnostic}`);
        ctx.skip(probe.diagnostic);
      }
      await ui.runPlaywright(grep);
    }, 170_000);
  }
});

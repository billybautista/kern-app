import { afterAll, beforeAll, describe, it } from "vitest";
import { createDoubleUi, probeChromium } from "./double-ui-runner.ts";

const ui = createDoubleUi({ port: 5178, spec: "f12e-models.pw.ts" });

describe("F-12e Model per task in the app", () => {
  beforeAll(() => ui.start(), 60_000);
  afterAll(() => ui.stop(), 30_000);

  const acceptance: Array<[string, string]> = [
    [
      "the model of a task changes at plan approval and goes back to the one of its size @AC-2",
      "@PLAN-MODEL",
    ],
    [
      "the model of a task changes in the panel, and a finished task stays read-only @AC-2",
      "@PANEL-MODEL",
    ],
    [
      "the usage limit notice appears with the provider and the reset, and goes away @AC-4",
      "@LIMIT-NOTICE",
    ],
  ];

  for (const [title, grep] of acceptance) {
    it(title, async (ctx) => {
      const probe = probeChromium();
      if (!probe.available) {
        console.warn(`[F-12e browser skipped] ${probe.diagnostic}`);
        ctx.skip(probe.diagnostic);
      }
      await ui.runPlaywright(grep);
    }, 170_000);
  }
});

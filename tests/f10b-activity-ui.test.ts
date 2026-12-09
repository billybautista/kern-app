import { afterAll, beforeAll, describe, it } from "vitest";
import { createDoubleUi, probeChromium } from "./double-ui-runner.ts";

const ui = createDoubleUi({ port: 5183, spec: "f10b-activity.pw.ts" });

describe("F-10b live activity of the agents in the app", () => {
  beforeAll(() => ui.start(), 60_000);
  afterAll(() => ui.stop(), 30_000);

  const acceptance: Array<[string, string]> = [
    ["a chat turn is followed live @AC-7", "@AC-7-chat"],
    ["a feature turn is followed live @AC-7", "@AC-7-feature"],
  ];

  for (const [title, grep] of acceptance) {
    it(title, async (ctx) => {
      const probe = probeChromium();
      if (!probe.available) {
        console.warn(`[F-10b browser skipped] ${probe.diagnostic}`);
        ctx.skip(probe.diagnostic);
      }
      await ui.runPlaywright(grep);
    }, 170_000);
  }
});

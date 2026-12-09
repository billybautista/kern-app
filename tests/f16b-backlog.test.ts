import { afterAll, beforeAll, describe, it } from "vitest";
import { createDoubleUi, probeChromium } from "./double-ui-runner.ts";

const ui = createDoubleUi({ port: 5182, spec: "f16b-backlog.pw.ts" });

describe("F-16b Proposed tasks in the chat", () => {
  beforeAll(() => ui.start(), 60_000);
  afterAll(() => ui.stop(), 30_000);

  it("adjusting and confirming opens the board @AC-6", async (ctx) => {
    const probe = probeChromium();
    if (!probe.available) {
      console.warn(`[F-16b browser skipped] ${probe.diagnostic}`);
      ctx.skip(probe.diagnostic);
    }
    await ui.runPlaywright("@AC-6");
  }, 170_000);
});

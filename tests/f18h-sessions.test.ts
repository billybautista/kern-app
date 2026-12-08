import { afterAll, beforeAll, describe, it } from "vitest";
import { createDoubleUi, probeChromium } from "./double-ui-runner.ts";

const ui = createDoubleUi({ port: 5179, spec: "f18h-sessions.pw.ts" });

describe("F-18h Sessions and their board in the app", () => {
  beforeAll(() => ui.start(), 60_000);
  afterAll(() => ui.stop(), 30_000);

  const acceptance: Array<[string, string]> = [
    ["a project only offers its repos to its sessions @AC-1", "@AC-1"],
    ["the board shows up with the second task and stays live @AC-2", "@AC-2"],
    ["a decision is answered without losing the draft @AC-3", "@AC-3"],
  ];

  for (const [title, grep] of acceptance) {
    it(title, async (ctx) => {
      const probe = probeChromium();
      if (!probe.available) {
        console.warn(`[F-18h browser skipped] ${probe.diagnostic}`);
        ctx.skip(probe.diagnostic);
      }
      await ui.runPlaywright(grep);
    }, 170_000);
  }
});

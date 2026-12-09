import { afterAll, beforeAll, describe, it } from "vitest";
import { createDoubleUi, probeChromium } from "./double-ui-runner.ts";

const ui = createDoubleUi({ port: 5186, spec: "f18c-project-workflow.pw.ts" });

describe("F-18c Workflow of a project and task sizes", () => {
  beforeAll(() => ui.start(), 60_000);
  afterAll(() => ui.stop(), 30_000);

  for (const [name, tag] of [
    ["configures the workflow from the project view", "@AC-5"],
    ["shows and changes the size of a task", "@AC-6"],
    ["splits a large task in its session", "@AC-8"],
    ["approves brief and plan together", "@AC-4"],
  ] as const) {
    it(`${name} ${tag}`, async (ctx) => {
      const probe = probeChromium();
      if (!probe.available) {
        console.warn(`[F-18c browser skipped] ${probe.diagnostic}`);
        ctx.skip(probe.diagnostic);
      }
      await ui.runPlaywright(tag);
    }, 170_000);
  }
});

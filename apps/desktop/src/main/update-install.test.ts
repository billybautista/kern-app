import { describe, expect, it } from "vitest";
import { createKerndShutdown, handleBeforeQuit } from "./kernd-shutdown";
import type { FeatureActivity } from "./update-activity";
import type { UpdateDialogChoice, UpdateDialogKind } from "./update-copy";
import { createUpdateInstallFlow, offerPendingUpdate } from "./update-install";

function scripted(options: {
  version: string | null;
  activities: FeatureActivity[];
  choices: UpdateDialogChoice[];
}) {
  const calls: string[] = [];
  const dialogs: UpdateDialogKind[] = [];
  let activityIndex = 0;
  let choiceIndex = 0;
  const offer = offerPendingUpdate({
    version: options.version,
    warning: null,
    queryActivity: () => {
      calls.push("query");
      const activity = options.activities[activityIndex];
      activityIndex += 1;
      if (activity === undefined) {
        throw new Error("missing activity");
      }
      return Promise.resolve(activity);
    },
    showDialog: (kind) => {
      dialogs.push(kind);
      calls.push(`dialog:${kind}`);
      const choice = options.choices[choiceIndex];
      choiceIndex += 1;
      if (choice === undefined) {
        throw new Error("missing choice");
      }
      return Promise.resolve(choice);
    },
    shutdownOnce: () => {
      calls.push("shutdown");
      return Promise.resolve();
    },
    install: () => {
      calls.push("install");
    },
  });
  return { offer, calls, dialogs };
}

describe("pending update consent", () => {
  it("does nothing when no download is ready", async () => {
    const flow = scripted({ version: null, activities: [], choices: [] });
    await expect(flow.offer).resolves.toMatchObject({
      result: "not-downloaded",
    });
    expect(flow.calls).toEqual([]);
  });

  it("postpones without stopping kernd when the user dismisses the dialog", async () => {
    const flow = scripted({
      version: "0.1.1",
      activities: [{ kind: "idle" }],
      choices: ["postpone"],
    });
    await expect(flow.offer).resolves.toMatchObject({ result: "postponed" });
    expect(flow.calls).toEqual(["query", "dialog:idle"]);
  });

  it("does not install when feature activity is unknown", async () => {
    const flow = scripted({
      version: "0.1.1",
      activities: [{ kind: "unknown", reason: "timeout" }],
      choices: ["postpone"],
    });
    const outcome = await flow.offer;
    expect(outcome.result).toBe("postponed");
    expect(flow.dialogs).toEqual(["unknown"]);
    expect(flow.calls).not.toContain("shutdown");
    expect(flow.calls).not.toContain("install");
  });

  it("asks again when a later refresh finds running work", async () => {
    const flow = scripted({
      version: "0.1.1",
      activities: [{ kind: "idle" }, { kind: "running" }, { kind: "running" }],
      choices: ["confirm", "confirm"],
    });
    await expect(flow.offer).resolves.toMatchObject({
      result: "installed",
      warning: { version: "0.1.1", level: "running" },
    });
    expect(flow.dialogs).toEqual(["idle", "running"]);
    expect(flow.calls.slice(-2)).toEqual(["shutdown", "install"]);
  });

  it("treats an accepted running warning as covering a later idle refresh", async () => {
    const flow = scripted({
      version: "0.1.1",
      activities: [{ kind: "running" }, { kind: "idle" }],
      choices: ["confirm"],
    });
    await expect(flow.offer).resolves.toMatchObject({ result: "installed" });
    expect(flow.dialogs).toEqual(["running"]);
    expect(flow.calls).toEqual([
      "query",
      "dialog:running",
      "query",
      "shutdown",
      "install",
    ]);
  });
});

describe("update install flow", () => {
  it("checks before offering and skips the dialog when nothing downloaded", async () => {
    const calls: string[] = [];
    const flow = createUpdateInstallFlow({
      updater: {
        enabled: true,
        check: async () => {
          calls.push("check");
        },
        install: () => {
          calls.push("install");
        },
        pendingVersion: () => null,
      },
      queryActivity: async () => ({ kind: "idle" }),
      showDialog: async () => "confirm",
      shutdownOnce: async () => {
        calls.push("shutdown");
      },
    });
    await expect(flow.start()).resolves.toBe("not-downloaded");
    expect(calls).toEqual(["check"]);
  });

  it("asks again on a later menu action after a confirmed attempt was postponed", async () => {
    const calls: string[] = [];
    const activities: FeatureActivity[] = [
      // First attempt: confirm on running work, then the refresh cannot reach kernd.
      { kind: "running" },
      { kind: "unknown", reason: "timeout" },
      // Later attempts: work is still running.
      { kind: "running" },
      { kind: "running" },
    ];
    const choices: UpdateDialogChoice[] = [
      "confirm",
      "postpone",
      "postpone",
      "postpone",
    ];
    const flow = createUpdateInstallFlow({
      updater: {
        enabled: true,
        check: async () => {
          calls.push("check");
        },
        install: () => {
          calls.push("install");
        },
        pendingVersion: () => "1.0.1",
      },
      queryActivity: async () => {
        const activity = activities.shift();
        if (activity === undefined) {
          throw new Error("missing activity");
        }
        return activity;
      },
      showDialog: async (kind) => {
        calls.push(`dialog:${kind}`);
        const choice = choices.shift();
        if (choice === undefined) {
          throw new Error("missing choice");
        }
        return choice;
      },
      shutdownOnce: async () => {
        calls.push("shutdown");
      },
    });

    await expect(flow.start()).resolves.toBe("postponed");
    await expect(flow.checkFromMenu()).resolves.toBe("postponed");
    await expect(flow.offerInstall()).resolves.toBe("postponed");
    expect(calls).toEqual([
      "check",
      "dialog:running",
      "dialog:unknown",
      "check",
      "dialog:running",
      "dialog:running",
    ]);
    expect(calls).not.toContain("shutdown");
    expect(calls).not.toContain("install");
  });
});

describe("kernd shutdown", () => {
  it("runs the stop sequence once", async () => {
    let stops = 0;
    const shutdown = createKerndShutdown({
      stop: async () => {
        stops += 1;
      },
    });
    await Promise.all([shutdown.shutdownOnce(), shutdown.shutdownOnce()]);
    expect(stops).toBe(1);
    expect(shutdown.isComplete()).toBe(true);
  });

  it("lets a normal quit stop kernd without installing", () => {
    const calls: string[] = [];
    const event = {
      preventDefault: () => {
        calls.push("prevent");
      },
    };
    handleBeforeQuit(event, {
      shutdownComplete: false,
      supervisorRunning: true,
      shutdownOnce: () => {
        calls.push("shutdown");
        return Promise.resolve();
      },
      quit: () => {
        calls.push("quit");
      },
    });
    expect(calls[0]).toBe("prevent");
    expect(calls).toContain("shutdown");
    expect(calls).not.toContain("install");
  });

  it("does not interrupt a quit that already stopped kernd", () => {
    let prevented = false;
    handleBeforeQuit(
      {
        preventDefault: () => {
          prevented = true;
        },
      },
      {
        shutdownComplete: true,
        supervisorRunning: false,
        shutdownOnce: () => Promise.resolve(),
        quit: () => {
          throw new Error("quit should not be called again");
        },
      },
    );
    expect(prevented).toBe(false);
  });
});

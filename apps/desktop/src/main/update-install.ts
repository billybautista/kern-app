import type { FeatureActivity } from "./update-activity";
import type { UpdateDialogChoice, UpdateDialogKind } from "./update-copy";

export type InstallWarning = {
  version: string;
  level: "idle" | "running";
} | null;

export type PendingUpdateOffer = {
  result: "installed" | "postponed" | "not-downloaded";
  warning: InstallWarning;
};

const MAX_OFFER_STEPS = 8;

function warningCovers(
  warning: InstallWarning,
  version: string,
  activity: FeatureActivity,
): boolean {
  if (warning === null || warning.version !== version) {
    return false;
  }
  if (warning.level === "running") {
    return activity.kind === "running" || activity.kind === "idle";
  }
  return warning.level === "idle" && activity.kind === "idle";
}

/**
 * Refreshes feature activity before installing. A running feature that the
 * previous confirmation did not mention forces another dialog. Postponing or
 * dismissing leaves the download pending, does not stop kernd, and drops the
 * confirmation: a later attempt always asks again.
 */
export async function offerPendingUpdate(input: {
  version: string | null;
  warning: InstallWarning;
  queryActivity: () => Promise<FeatureActivity>;
  showDialog: (
    kind: UpdateDialogKind,
    version: string,
  ) => Promise<UpdateDialogChoice>;
  shutdownOnce: () => Promise<void>;
  install: () => void;
}): Promise<PendingUpdateOffer> {
  const version = input.version;
  if (version === null) {
    return { result: "not-downloaded", warning: input.warning };
  }
  let warning = input.warning;
  for (let step = 0; step < MAX_OFFER_STEPS; step += 1) {
    let activity: FeatureActivity;
    try {
      activity = await input.queryActivity();
    } catch {
      activity = { kind: "unknown", reason: "error" };
    }
    if (activity.kind === "unknown") {
      const choice = await input.showDialog("unknown", version);
      if (choice !== "confirm") {
        return { result: "postponed", warning: null };
      }
      continue;
    }
    if (!warningCovers(warning, version, activity)) {
      const choice = await input.showDialog(activity.kind, version);
      if (choice !== "confirm") {
        return { result: "postponed", warning: null };
      }
      warning = { version, level: activity.kind };
      continue;
    }
    await input.shutdownOnce();
    input.install();
    return { result: "installed", warning };
  }
  return { result: "postponed", warning: null };
}

export function createUpdateInstallFlow(deps: {
  updater: {
    enabled: boolean;
    check: () => Promise<void>;
    install: () => void;
    pendingVersion: () => string | null;
  };
  queryActivity: () => Promise<FeatureActivity>;
  showDialog: (
    kind: UpdateDialogKind,
    version: string,
  ) => Promise<UpdateDialogChoice>;
  shutdownOnce: () => Promise<void>;
}): {
  start: () => Promise<PendingUpdateOffer["result"]>;
  checkFromMenu: () => Promise<PendingUpdateOffer["result"]>;
  offerInstall: () => Promise<PendingUpdateOffer["result"]>;
} {
  let tail: Promise<void> = Promise.resolve();

  // Each attempt starts without consent. A confirmation only spares a second
  // dialog inside the same attempt, never a later menu action.
  const runOffer = async (): Promise<PendingUpdateOffer["result"]> => {
    const outcome = await offerPendingUpdate({
      version: deps.updater.pendingVersion(),
      warning: null,
      queryActivity: deps.queryActivity,
      showDialog: deps.showDialog,
      shutdownOnce: deps.shutdownOnce,
      install: () => {
        deps.updater.install();
      },
    });
    return outcome.result;
  };

  const enqueue = (
    work: () => Promise<PendingUpdateOffer["result"]>,
  ): Promise<PendingUpdateOffer["result"]> => {
    const run = tail.then(work);
    tail = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  };

  const afterCheck = (): Promise<PendingUpdateOffer["result"]> =>
    enqueue(async () => {
      if (!deps.updater.enabled) {
        return "not-downloaded";
      }
      await deps.updater.check();
      if (deps.updater.pendingVersion() === null) {
        return "not-downloaded";
      }
      return runOffer();
    });

  return {
    start: afterCheck,
    checkFromMenu: afterCheck,
    offerInstall: () => enqueue(runOffer),
  };
}

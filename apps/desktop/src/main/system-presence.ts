import type { SystemCopy, SystemLocale } from "./system-copy";
import { systemCopy } from "./system-copy";

export interface OpenFeatureTarget {
  workspaceId: string;
  featureId: string;
}

export interface ActivityFeature {
  id: string;
  workspaceId: string;
  title: string;
  status: string;
  pendingTasks: number;
}

export interface ActivitySnapshot {
  runningFeatures: ActivityFeature[];
  pendingFeatures: ActivityFeature[];
}

export type CloseAction = "close" | "hide" | "stay" | "quit";
export type CloseChoice = "background" | "quit" | "cancel";

export interface PresenceHost {
  queryActivity(): Promise<ActivitySnapshot | null>;
  notify(notice: {
    title: string;
    body: string;
    target: OpenFeatureTarget;
  }): void;
  setTray(
    snapshot: ActivitySnapshot,
    openFeature: (target: OpenFeatureTarget) => void,
  ): void;
  confirmClose(): Promise<CloseChoice>;
  focusFeature(target: OpenFeatureTarget): void;
}

export interface TaskCreatedNotice {
  id: string;
  featureId: string;
  workspaceId: string;
  title: string;
  /** A technical block: the task stopped and cannot go on by itself. */
  blocked?: boolean;
}

export interface FeatureFinishedNotice {
  eventId: string;
  feature: {
    id: string;
    workspaceId: string;
    title: string;
  };
}

/**
 * Notifications, menu-bar activity and the close decision.
 * Electron widgets stay behind {@link PresenceHost} so tests can double them.
 */
export class SystemPresence {
  private readonly seenTasks = new Set<string>();
  private readonly seenFinishes = new Set<string>();
  private lastActivity: ActivitySnapshot | null = null;
  private pendingTarget: OpenFeatureTarget | null = null;
  private closing: Promise<CloseAction> | null = null;
  private copy: SystemCopy;

  constructor(
    private readonly host: PresenceHost,
    locale: SystemLocale = "es",
  ) {
    this.copy = systemCopy(locale);
  }

  setLocale(locale: SystemLocale): void {
    this.copy = systemCopy(locale);
  }

  noteTaskCreated(task: TaskCreatedNotice): void {
    if (this.seenTasks.has(task.id)) {
      return;
    }
    this.seenTasks.add(task.id);
    const known = task.workspaceId || this.workspaceFor(task.featureId);
    if (known) {
      this.notifyTask(task, known);
      return;
    }
    void this.refresh().then(() => {
      const workspaceId = this.workspaceFor(task.featureId);
      if (workspaceId) {
        this.notifyTask(task, workspaceId);
      }
    });
  }

  private notifyTask(task: TaskCreatedNotice, workspaceId: string): void {
    this.host.notify({
      title: task.blocked ? this.copy.blockedTitle : this.copy.taskTitle,
      body: task.blocked
        ? this.copy.blockedBody(task.title)
        : this.copy.taskBody(task.title),
      target: { workspaceId, featureId: task.featureId },
    });
  }

  private workspaceFor(featureId: string): string | null {
    const features = [
      ...(this.lastActivity?.runningFeatures ?? []),
      ...(this.lastActivity?.pendingFeatures ?? []),
    ];
    return (
      features.find((feature) => feature.id === featureId)?.workspaceId ?? null
    );
  }

  noteFeatureFinished(notice: FeatureFinishedNotice): void {
    if (this.seenFinishes.has(notice.eventId)) {
      return;
    }
    this.seenFinishes.add(notice.eventId);
    this.host.notify({
      title: this.copy.finishedTitle,
      body: this.copy.finishedBody(notice.feature.title),
      target: {
        workspaceId: notice.feature.workspaceId,
        featureId: notice.feature.id,
      },
    });
  }

  async refresh(): Promise<ActivitySnapshot | null> {
    const snapshot = await this.host.queryActivity();
    if (snapshot === null) {
      return this.lastActivity;
    }
    this.lastActivity = snapshot;
    this.host.setTray(snapshot, (target) => {
      this.openFeature(target);
    });
    return snapshot;
  }

  openFeature(target: OpenFeatureTarget): void {
    this.pendingTarget = target;
    this.host.focusFeature(target);
  }

  consumeOpenFeature(): OpenFeatureTarget | null {
    const target = this.pendingTarget;
    this.pendingTarget = null;
    return target;
  }

  /**
   * One dialog at a time. A second request while the first is open does not
   * stack another dialog. Activity is read again when the person answers.
   */
  requestClose(kind: "window" | "quit"): Promise<CloseAction> {
    if (this.closing !== null) {
      return Promise.resolve("stay");
    }
    const job = this.decide(kind);
    this.closing = job;
    return job.finally(() => {
      this.closing = null;
    });
  }

  private async decide(kind: "window" | "quit"): Promise<CloseAction> {
    const before = await this.readActivity();
    if (before.runningFeatures.length === 0) {
      return kind === "quit" ? "quit" : "close";
    }
    const choice = await this.host.confirmClose();
    const after = await this.readActivity();
    if (after.runningFeatures.length === 0) {
      return kind === "quit" ? "quit" : "close";
    }
    if (choice === "cancel") {
      return "stay";
    }
    if (choice === "background") {
      return "hide";
    }
    return "quit";
  }

  private async readActivity(): Promise<ActivitySnapshot> {
    try {
      const fresh = await this.host.queryActivity();
      if (fresh !== null) {
        this.lastActivity = fresh;
        return fresh;
      }
    } catch {
      // Keep the last snapshot when the daemon cannot be reached.
    }
    return this.lastActivity ?? { runningFeatures: [], pendingFeatures: [] };
  }
}

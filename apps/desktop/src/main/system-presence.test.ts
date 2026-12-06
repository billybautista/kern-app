import { describe, expect, it, vi } from "vitest";
import type { ActivitySnapshot, CloseChoice } from "./system-presence";
import { SystemPresence } from "./system-presence";

const running: ActivitySnapshot = {
  runningFeatures: [
    {
      id: "feat-run",
      workspaceId: "ws-1",
      title: "En curso",
      status: "running",
      pendingTasks: 0,
    },
  ],
  pendingFeatures: [
    {
      id: "feat-wait",
      workspaceId: "ws-2",
      title: "Pendiente",
      status: "waiting_for_user",
      pendingTasks: 1,
    },
  ],
};

const idle: ActivitySnapshot = { runningFeatures: [], pendingFeatures: [] };

function host(initial: ActivitySnapshot | null) {
  const record = {
    notifications: [] as Array<{ title: string; body: string }>,
    trays: [] as ActivitySnapshot[],
    confirms: 0,
    focused: [] as string[],
    choice: "cancel" as CloseChoice,
    snapshot: initial,
    queryActivity(): Promise<ActivitySnapshot | null> {
      return Promise.resolve(record.snapshot);
    },
    notify(notice: { title: string; body: string }) {
      record.notifications.push({ title: notice.title, body: notice.body });
    },
    setTray(next: ActivitySnapshot) {
      record.trays.push(next);
    },
    confirmClose(): Promise<CloseChoice> {
      record.confirms += 1;
      return Promise.resolve(record.choice);
    },
    focusFeature(target: { featureId: string }) {
      record.focused.push(target.featureId);
    },
  };
  return record;
}

describe("system presence @AC-2 @AC-5", () => {
  it("notifies once per human task and terminal transition @AC-2", () => {
    const double = host(running);
    const presence = new SystemPresence(double);
    const task = {
      id: "task-1",
      featureId: "feat-wait",
      workspaceId: "ws-2",
      title: "Aprobar brief",
    };
    presence.noteTaskCreated(task);
    presence.noteTaskCreated(task);
    presence.noteFeatureFinished({
      eventId: "feat-run:completed:t",
      feature: { id: "feat-run", workspaceId: "ws-1", title: "En curso" },
    });
    presence.noteFeatureFinished({
      eventId: "feat-run:completed:t",
      feature: { id: "feat-run", workspaceId: "ws-1", title: "En curso" },
    });
    expect(double.notifications).toHaveLength(2);
    expect(double.notifications[0]?.title).toBe("Kern te necesita");
    expect(double.notifications[1]?.title).toBe("Una feature terminó");
  });

  it("keeps one close dialog and re-reads activity before applying it @AC-2", async () => {
    const double = host(running);
    const presence = new SystemPresence(double);
    let release: (choice: CloseChoice) => void = () => {};
    double.confirmClose = () => {
      double.confirms += 1;
      return new Promise((resolve) => {
        release = resolve;
      });
    };
    const first = presence.requestClose("window");
    await vi.waitFor(() => {
      expect(double.confirms).toBe(1);
    });
    const second = await presence.requestClose("quit");
    expect(second).toBe("stay");
    double.snapshot = idle;
    release("quit");
    expect(await first).toBe("close");
  });

  it("offers background, quit and cancel while a feature is running @AC-2", async () => {
    const double = host(running);
    const presence = new SystemPresence(double);
    double.choice = "background";
    expect(await presence.requestClose("window")).toBe("hide");
    double.choice = "quit";
    expect(await presence.requestClose("quit")).toBe("quit");
    double.choice = "cancel";
    expect(await presence.requestClose("window")).toBe("stay");
    expect(double.confirms).toBe(3);
  });

  it("closes without a dialog when nothing is running @AC-2", async () => {
    const double = host(idle);
    const presence = new SystemPresence(double);
    expect(await presence.requestClose("window")).toBe("close");
    expect(await presence.requestClose("quit")).toBe("quit");
    expect(double.confirms).toBe(0);
  });

  it("uses the last snapshot when the daemon query fails @AC-2", async () => {
    const double = host(running);
    const presence = new SystemPresence(double);
    await presence.refresh();
    double.queryActivity = () => Promise.reject(new Error("down"));
    double.choice = "cancel";
    expect(await presence.requestClose("window")).toBe("stay");
    expect(double.confirms).toBe(1);
  });

  it("opens the exact feature from the tray and keeps the target until consumed @AC-5", async () => {
    const double = host(running);
    const presence = new SystemPresence(double);
    await presence.refresh();
    const snapshot = double.trays[0];
    expect(snapshot?.runningFeatures.map((feature) => feature.id)).toEqual([
      "feat-run",
    ]);
    expect(snapshot?.pendingFeatures.map((feature) => feature.id)).toEqual([
      "feat-wait",
    ]);
    presence.openFeature({ workspaceId: "ws-2", featureId: "feat-wait" });
    expect(double.focused).toEqual(["feat-wait"]);
    expect(presence.consumeOpenFeature()).toEqual({
      workspaceId: "ws-2",
      featureId: "feat-wait",
    });
    expect(presence.consumeOpenFeature()).toBeNull();
  });

  it("uses English native copy when the renderer selects it @AC-5", () => {
    const double = host(idle);
    const presence = new SystemPresence(double, "en");
    presence.noteTaskCreated({
      id: "task-en",
      featureId: "feat-wait",
      workspaceId: "ws-2",
      title: "Review",
    });
    expect(double.notifications[0]?.title).toBe("Kern needs you");
    presence.setLocale("es");
    presence.noteFeatureFinished({
      eventId: "other",
      feature: { id: "feat-run", workspaceId: "ws-1", title: "Listo" },
    });
    expect(double.notifications[1]?.title).toBe("Una feature terminó");
  });
});

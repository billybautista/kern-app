import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type {
  FeatureDetail,
  FeatureSizeInfo,
  HumanTaskItem,
} from "protocol-ts";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import { createFakeKerndClient } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { TaskCard } from "./TaskCard";
import { TaskSizePanel } from "./TaskSizePanel";
import type { FeatureActions } from "./use-feature-actions";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function size(patch: Partial<FeatureSizeInfo> = {}): FeatureSizeInfo {
  return {
    suggested: "small",
    reason: "Cambia un texto.",
    chosen: null,
    effective: "small",
    promotionReasons: [],
    splitRequested: false,
    ...patch,
  };
}

function renderPanel(info: FeatureSizeInfo, onSplit?: () => Promise<void>) {
  const fake = createFakeKerndClient();
  const sent: { method: string; params: unknown }[] = [];
  fake.request = (async (method: string, params: unknown) => {
    sent.push({ method, params });
    return { id: "feat-1" } as FeatureDetail;
  }) as typeof fake.request;
  setKerndClientForTests(fake);
  renderWithProviders(
    <TaskSizePanel
      featureId="feat-1"
      size={info}
      briefVersion={2}
      blocked={false}
      onFeature={() => {}}
      onSplit={onSplit}
    />,
  );
  return sent;
}

describe("task size", () => {
  it("shows the suggestion and lets the user change it before starting @AC-6", async () => {
    const sent = renderPanel(size());
    expect(screen.getByTestId("task-size-reason").textContent).toContain(
      "Cambia un texto.",
    );
    fireEvent.click(screen.getByRole("combobox", { name: "Tamaño" }));
    fireEvent.click(await screen.findByRole("option", { name: "Normal" }));
    await waitFor(() =>
      expect(sent).toContainEqual({
        method: "feature.set_size",
        params: { featureId: "feat-1", briefVersion: 2, size: "normal" },
      }),
    );
  });

  it("says why a small task became normal @AC-3", () => {
    renderPanel(
      size({ effective: "normal", promotionReasons: ["schema_change"] }),
    );
    expect(screen.getByTestId("task-size-promotion").textContent).toContain(
      "cambio de esquema",
    );
    expect(screen.queryByTestId("task-split")).toBeNull();
  });

  it("offers to split a large task or to run it as it is @AC-8", async () => {
    const onSplit = vi.fn(async () => {});
    const sent = renderPanel(
      size({ suggested: "large", effective: "large" }),
      onSplit,
    );
    fireEvent.click(screen.getByTestId("task-split"));
    expect(onSplit).toHaveBeenCalledOnce();
    expect(sent).toHaveLength(0);
    await waitFor(() =>
      expect(
        (screen.getByTestId("task-start") as HTMLButtonElement).disabled,
      ).toBe(false),
    );
    fireEvent.click(screen.getByTestId("task-start"));
    await waitFor(() =>
      expect(sent[0]).toEqual({
        method: "feature.start",
        params: { featureId: "feat-1" },
      }),
    );
  });

  it("answers brief and plan in one card, and a change needs its text @AC-4", () => {
    setKerndClientForTests(createFakeKerndClient());
    const respond = vi.fn(async () => true);
    const task: HumanTaskItem = {
      id: "task-1",
      featureId: "feat-1",
      step: "brief_plan",
      kind: "approval",
      title: "Aprobar brief y plan",
      instructionsMd:
        '## Brief v1\n\nAgrega un reporte.\n\n## Plan 1\n\n```json\n{"repos":[{"repo":"app","steps":["Crear el reporte"]}]}\n```',
      options: [
        { id: "approve", label: "Aprobar brief y plan" },
        { id: "revise_brief", label: "Cambiar el brief" },
        { id: "revise_plan", label: "Cambiar el plan" },
      ],
      expectedResponse: "",
      status: "pending",
      createdAt: "2026-01-01T00:00:00Z",
    };
    renderWithProviders(
      <TaskCard
        task={task}
        actions={
          {
            busy: null,
            errorKey: null,
            respond,
          } as unknown as FeatureActions
        }
        deliveryRevision={null}
      />,
    );
    expect(screen.getByText("Crear el reporte")).toBeTruthy();
    const change = screen.getByRole("button", {
      name: "Cambiar el plan",
    }) as HTMLButtonElement;
    expect(change.disabled).toBe(true);
    fireEvent.click(
      screen.getByRole("button", { name: "Aprobar brief y plan" }),
    );
    expect(respond).toHaveBeenCalledWith(task, { selectedOption: "approve" });
  });
});

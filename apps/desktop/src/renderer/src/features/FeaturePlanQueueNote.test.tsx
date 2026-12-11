import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { FeatureDetail, HumanTaskItem } from "protocol-ts";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import { createFakeKerndClient } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { FeaturePlanQueueNote } from "./FeaturePlanQueueNote";
import { featureWaitsForUser, pendingTasks } from "./follow-model";
import type { FeatureActions } from "./use-feature-actions";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const actions: FeatureActions = {
  busy: null,
  errorKey: null,
  clearError: () => {},
  pause: async () => true,
  resume: async () => true,
  cancel: async () => true,
  respond: async () => true,
  setTaskModel: async () => null,
};

const blocked = [
  { featureId: "feat-29", readableId: "FEAT-029", title: "Login" },
];

describe("FeaturePlanQueueNote", () => {
  it("names the blocked task, opens it and goes on without it", async () => {
    const fake = createFakeKerndClient();
    const sent: { method: string; params: unknown }[] = [];
    fake.request = (async (method: string, params: unknown) => {
      sent.push({ method, params });
      return { id: "feat-30" } as FeatureDetail;
    }) as typeof fake.request;
    setKerndClientForTests(fake);
    const onOpenFeature = vi.fn();
    const onFeature = vi.fn();
    renderWithProviders(
      <FeaturePlanQueueNote
        reason="blocked"
        featureId="feat-30"
        dependencies={blocked}
        actions={actions}
        onFeature={onFeature}
        onOpenFeature={onOpenFeature}
      />,
    );
    expect(screen.getByTestId("feature-plan-queue").textContent).toContain(
      "Espera a FEAT-029, que está bloqueada.",
    );
    fireEvent.click(screen.getByTestId("feature-plan-queue-dependency"));
    expect(onOpenFeature).toHaveBeenCalledWith("feat-29");
    fireEvent.click(screen.getByTestId("feature-plan-queue-skip"));
    await waitFor(() => expect(onFeature).toHaveBeenCalledOnce());
    expect(sent).toEqual([
      {
        method: "feature.skip_blocked_dependencies",
        params: { featureId: "feat-30" },
      },
    ]);
  });

  it("keeps the plain note for any other wait", () => {
    renderWithProviders(<FeaturePlanQueueNote reason="dependencies" />);
    expect(screen.queryByTestId("feature-plan-queue-skip")).toBeNull();
  });
});

describe("tasks left on the side", () => {
  const task = (id: string, blocking: boolean): HumanTaskItem => ({
    id,
    featureId: "feat-1",
    step: "developer",
    kind: "question",
    title: id,
    instructionsMd: "",
    options: [],
    expectedResponse: "",
    status: "pending",
    createdAt: "2026-12-11T10:00:00.000Z",
    blocking,
  });

  it("do not make the task wait for the user and come after what does", () => {
    expect(featureWaitsForUser("feat-1", [task("side", false)])).toBe(false);
    expect(featureWaitsForUser("feat-1", [task("stop", true)])).toBe(true);
    expect(
      pendingTasks([task("side", false), task("stop", true)]).map(
        (item) => item.id,
      ),
    ).toEqual(["stop", "side"]);
  });
});

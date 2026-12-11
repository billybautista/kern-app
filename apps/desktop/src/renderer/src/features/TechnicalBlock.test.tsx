import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { HumanTaskItem } from "protocol-ts";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { TaskCard } from "./TaskCard";
import type { FeatureActions } from "./use-feature-actions";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const task: HumanTaskItem = {
  id: "task-1",
  featureId: "feat-1",
  step: "developer",
  kind: "technical_block",
  title: "Bloqueo técnico en paso 'developer'",
  instructionsMd: "Dev no pudo arrancar con antigravity.",
  options: [],
  expectedResponse: "",
  status: "pending",
  createdAt: "2026-01-01T00:00:00Z",
};

describe("technical block", () => {
  it("lets the user resume or cancel a task that cannot go on", async () => {
    const resume = vi.fn(async () => true);
    const cancel = vi.fn(async () => true);
    renderWithProviders(
      <TaskCard
        task={task}
        actions={
          {
            busy: null,
            errorKey: null,
            resume,
            cancel,
          } as unknown as FeatureActions
        }
      />,
    );
    fireEvent.click(screen.getByTestId("technical-resume"));
    expect(resume).toHaveBeenCalledOnce();

    fireEvent.click(screen.getByTestId("technical-cancel"));
    fireEvent.change(await screen.findByLabelText("Motivo (opcional)"), {
      target: { value: "Antigravity no anda" },
    });
    fireEvent.click(screen.getByTestId("feature-cancel-confirm"));
    expect(cancel).toHaveBeenCalledWith("Antigravity no anda");
    await waitFor(() =>
      expect(screen.queryByTestId("feature-cancel-dialog")).toBeNull(),
    );
  });
});

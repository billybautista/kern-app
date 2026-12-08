import { cleanup, fireEvent, screen } from "@testing-library/react";
import type { FeatureTaskInfo } from "protocol-ts";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setLocale } from "../state/locale-store";
import { makeProvider } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { TaskModelControl } from "./TaskModelControl";
import type { FeatureActions } from "./use-feature-actions";

afterEach(() => {
  cleanup();
  setLocale("es");
  resetRendererTestState();
});

const PROVIDERS = [
  makeProvider({
    id: "claude",
    name: "Claude",
    models: [{ id: "sonnet", name: "Sonnet", isDefault: true, efforts: [] }],
  }),
  makeProvider({ id: "codex", name: "Codex" }),
];

function task(overrides: Partial<FeatureTaskInfo> = {}): FeatureTaskInfo {
  return {
    id: "t1",
    stepId: "dev",
    repoId: "repo-1",
    title: "Crear el hook",
    size: "normal",
    status: "pending",
    provider: "claude",
    model: "sonnet",
    modelChosen: false,
    ...overrides,
  };
}

function actionsWith(
  setTaskModel: FeatureActions["setTaskModel"],
): FeatureActions {
  return { busy: null, setTaskModel } as unknown as FeatureActions;
}

function renderControl(info: FeatureTaskInfo, actions: FeatureActions) {
  renderWithProviders(
    <TaskModelControl task={info} providers={PROVIDERS} actions={actions} />,
  );
}

describe("task model control", () => {
  it("shows the model and keeps the picker closed until asked", () => {
    renderControl(task(), actionsWith(vi.fn()));
    expect(screen.getByTestId("task-model-summary").textContent).toBe(
      "Claude · Sonnet",
    );
    expect(screen.queryByRole("combobox")).toBeNull();
    fireEvent.click(
      screen.getByRole("button", {
        name: "Cambiar el modelo de Crear el hook",
      }),
    );
    expect(
      screen.getByRole("combobox", { name: "IA de Crear el hook" }),
    ).toBeTruthy();
  });

  it("sends the choice and offers the way back only for a chosen model", async () => {
    const setTaskModel = vi.fn().mockResolvedValue(null);
    renderControl(task({ modelChosen: true }), actionsWith(setTaskModel));
    fireEvent.click(screen.getByTestId("task-model-toggle"));
    fireEvent.click(
      screen.getByRole("combobox", { name: "IA de Crear el hook" }),
    );
    fireEvent.click(await screen.findByRole("option", { name: "Codex" }));
    expect(setTaskModel).toHaveBeenCalledWith(expect.anything(), {
      provider: "codex",
      model: "",
    });
    fireEvent.click(screen.getByTestId("task-model-reset"));
    expect(setTaskModel).toHaveBeenLastCalledWith(expect.anything(), null);
  });

  it("is read-only once the task is done", () => {
    renderControl(task({ status: "done" }), actionsWith(vi.fn()));
    expect(screen.getByTestId("task-model-summary").textContent).toBe(
      "Claude · Sonnet",
    );
    expect(screen.queryByTestId("task-model-toggle")).toBeNull();
  });

  it("says a change on a running task applies to its next attempt", () => {
    renderControl(task({ status: "running" }), actionsWith(vi.fn()));
    fireEvent.click(screen.getByTestId("task-model-toggle"));
    expect(screen.getByTestId("task-model-next-attempt").textContent).toContain(
      "próximo intento",
    );
  });

  it("does not mention the next attempt while the task waits for a limit", () => {
    renderWithProviders(
      <TaskModelControl
        task={task({ status: "running" })}
        providers={PROVIDERS}
        actions={actionsWith(vi.fn())}
        waitingForLimit
      />,
    );
    fireEvent.click(screen.getByTestId("task-model-toggle"));
    expect(screen.queryByTestId("task-model-next-attempt")).toBeNull();
  });

  it("renders nothing without a provider", () => {
    renderControl(task({ provider: "" }), actionsWith(vi.fn()));
    expect(screen.queryByTestId("task-model")).toBeNull();
  });
});

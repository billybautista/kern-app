import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { KernApi } from "../../shared/kern-api";
import { App } from "./App";
import { setRightPanelOpen } from "./state/layout-store";
import { resetRendererTestState } from "./testing/render-app";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function setKernApi(api: KernApi): void {
  Object.defineProperty(window, "kern", {
    configurable: true,
    enumerable: true,
    value: api,
    writable: true,
  });
}

describe("App layout", () => {
  it("renders three columns and the Kern title without window.kern @AC-4", () => {
    expect(window.kern).toBeUndefined();

    setRightPanelOpen(true);
    render(<App />);

    expect(screen.getByTestId("sidebar")).toBeTruthy();
    expect(screen.getByTestId("center-panel")).toBeTruthy();
    expect(screen.getByTestId("right-panel")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Kern" })).toBeTruthy();
    expect(screen.getByText("Modo web")).toBeTruthy();
  });

  it("renders three columns and the Kern title when window.kern exists @AC-4", () => {
    setKernApi({
      platform: "darwin",
      versions: {
        electron: "39.0.0",
        chrome: "130.0.0",
        node: "22.0.0",
        app: "0.0.0",
      },
      kernd: {
        getConnection: async () => null,
        onStatus: () => () => {},
      },
      dialog: {
        pickFolder: async () => null,
      },
    });

    setRightPanelOpen(true);
    render(<App />);

    expect(screen.getByTestId("sidebar")).toBeTruthy();
    expect(screen.getByTestId("center-panel")).toBeTruthy();
    expect(screen.getByTestId("right-panel")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Kern" })).toBeTruthy();
    expect(screen.getByText("darwin · v0.0.0")).toBeTruthy();
  });

  it("keeps the right panel closed until the user opens it", () => {
    render(<App />);
    expect(screen.queryByTestId("right-panel")).toBeNull();
    // The panel has no button of its own: it opens with its shortcut.
    fireEvent.keyDown(window, { key: "\\", code: "Backslash", ctrlKey: true });
    expect(screen.getByTestId("right-panel")).toBeTruthy();
  });
});

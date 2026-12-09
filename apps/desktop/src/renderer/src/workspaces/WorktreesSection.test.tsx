import { cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import { setLocale } from "../state/locale-store";
import { createFakeKerndClient } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { WorktreesSection } from "./WorktreesSection";

afterEach(() => {
  cleanup();
  setLocale("es");
  resetRendererTestState();
});

describe("worktrees section", () => {
  it("shows what each worktree takes and cleans on demand", async () => {
    const fake = createFakeKerndClient();
    setKerndClientForTests(fake);
    renderWithProviders(<WorktreesSection workspaceId="ws-1" />);

    expect(await screen.findByText("1,5 GB")).toBeTruthy();
    expect(screen.getByText(/FEAT-1 · app/)).toBeTruthy();

    fireEvent.click(
      screen.getByRole("button", { name: "Limpiar lo entregado" }),
    );

    expect(await screen.findByText("Worktrees borrados: 1")).toBeTruthy();
    expect(fake.requests.map((entry) => entry.method)).toContain(
      "worktrees.cleanup",
    );
  });
});

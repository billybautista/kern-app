import { cleanup, fireEvent, screen } from "@testing-library/react";
import type { RepoLocalWork } from "protocol-ts";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { UseLocalWorkResult } from "../kernd-data/use-local-work";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { LocalWorkNotice } from "./LocalWorkNotice";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function repo(overrides: Partial<RepoLocalWork> = {}): RepoLocalWork {
  return {
    repoId: "r1",
    repo: "ditto",
    branch: "main",
    baseBranch: "main",
    commitsMissing: 0,
    uncommittedFiles: 68,
    ...overrides,
  };
}

function work(
  repos: RepoLocalWork[] | null,
  overrides: Partial<UseLocalWorkResult> = {},
): UseLocalWorkResult {
  return {
    repos,
    checking: false,
    error: null,
    recheck: vi.fn(async () => {}),
    publish: vi.fn(async () => true),
    ...overrides,
  };
}

describe("LocalWorkNotice", () => {
  it("shows nothing when every checkout is pushed", () => {
    renderWithProviders(
      <LocalWorkNotice
        work={work([])}
        disabled={false}
        onConfirmAnyway={() => {}}
      />,
    );
    expect(screen.queryByTestId("local-work")).toBeNull();
  });

  it("says what the tasks would miss and pushes it on the base branch", () => {
    const state = work([repo({ commitsMissing: 2 })]);
    renderWithProviders(
      <LocalWorkNotice
        work={state}
        disabled={false}
        onConfirmAnyway={() => {}}
      />,
    );
    expect(
      screen.getByText("68 archivos sin commitear · 2 commits sin subir"),
    ).toBeTruthy();
    fireEvent.click(screen.getByTestId("local-work-publish"));
    expect(state.publish).toHaveBeenCalledWith("r1");
  });

  it("on another branch it explains instead of pushing", () => {
    renderWithProviders(
      <LocalWorkNotice
        work={work([
          repo({ branch: "feature", commitsMissing: 1, uncommittedFiles: 0 }),
        ])}
        disabled={false}
        onConfirmAnyway={() => {}}
      />,
    );
    expect(screen.queryByTestId("local-work-publish")).toBeNull();
    expect(screen.getByText(/Estás en la branch feature/)).toBeTruthy();
  });

  it("checks again and lets the user approve anyway", () => {
    const state = work([repo()]);
    const confirm = vi.fn();
    renderWithProviders(
      <LocalWorkNotice
        work={state}
        disabled={false}
        onConfirmAnyway={confirm}
      />,
    );
    fireEvent.click(screen.getByTestId("local-work-recheck"));
    expect(state.recheck).toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("local-work-confirm-anyway"));
    expect(confirm).toHaveBeenCalled();
  });
});

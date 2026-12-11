import { cleanup, fireEvent, screen } from "@testing-library/react";
import type { EnvironmentIssue, ProviderInfo } from "protocol-ts";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { UseEnvironmentResult } from "../kernd-data/use-environment";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { EnvironmentIssues } from "./EnvironmentNotice";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function environment(
  issues: EnvironmentIssue[] | null,
  overrides: Partial<UseEnvironmentResult> = {},
): UseEnvironmentResult {
  return {
    issues,
    checking: false,
    recheck: vi.fn(async () => {}),
    ...overrides,
  };
}

const providers = [
  { id: "claude", name: "Claude Code" } as ProviderInfo,
] as const;

describe("EnvironmentIssues", () => {
  it("shows nothing when the machine has everything", () => {
    renderWithProviders(
      <EnvironmentIssues environment={environment([])} providers={providers} />,
    );
    expect(screen.queryByTestId("environment")).toBeNull();
  });

  it("names the provider, its agents and how to fix it, and checks again", () => {
    const state = environment([
      {
        kind: "provider_logged_out",
        subject: "claude",
        agents: ["Dev", "Tech Lead"],
        covered: false,
      },
      { kind: "gh_logged_out", covered: false },
    ]);
    renderWithProviders(
      <EnvironmentIssues environment={state} providers={providers} />,
    );
    const items = screen.getAllByTestId("environment-issue");
    expect(items).toHaveLength(2);
    expect(items[0]?.textContent).toContain("Claude Code");
    expect(items[0]?.textContent).toContain("Dev, Tech Lead");
    expect(items[1]?.textContent).toContain("gh auth login");
    fireEvent.click(screen.getByTestId("environment-recheck"));
    expect(state.recheck).toHaveBeenCalledTimes(1);
  });

  it("says a covered provider stops nothing", () => {
    renderWithProviders(
      <EnvironmentIssues
        environment={environment([
          {
            kind: "provider_missing",
            subject: "codex",
            agents: ["Dev"],
            covered: true,
          },
        ])}
        providers={providers}
      />,
    );
    const item = screen.getByTestId("environment-issue");
    expect(item.textContent).toContain("codex");
    expect(item.textContent).toMatch(/respaldo|backup/);
  });
});

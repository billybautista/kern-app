import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { Backlog } from "protocol-ts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import {
  createFakeKerndClient,
  type FakeKerndClient,
} from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { PlanLevelSection } from "./PlanLevel";

let fake: FakeKerndClient;

beforeEach(() => {
  fake = createFakeKerndClient();
  setKerndClientForTests(fake);
});

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function plan(overrides: Partial<Backlog> = {}): Backlog {
  return {
    threadId: "t1",
    version: 3,
    items: [],
    createdAt: "2026-12-11T00:00:00Z",
    level: "medium",
    teamReason: "One dev is enough for one screen.",
    team: [
      {
        id: "a-coord",
        name: "Coordinador",
        role: "pm",
        specialty: "",
        modelChain: [],
        modelsChanged: false,
        agentRules: [],
        projectRules: [],
        sessionRules: [],
      },
      {
        id: "a-tl",
        name: "Tech Lead",
        role: "tech_lead",
        specialty: "",
        modelChain: [],
        modelsChanged: false,
        agentRules: [],
        projectRules: [],
        sessionRules: [],
      },
    ],
    ...overrides,
  } as Backlog;
}

describe("PlanLevelSection", () => {
  it("says the level, why this team, and who works on a medium plan", () => {
    renderWithProviders(
      <PlanLevelSection
        backlog={plan()}
        level="medium"
        threadId="t1"
        editable
        onChanged={async () => {}}
      />,
    );
    expect(screen.getByTestId("plan-level").dataset.level).toBe("medium");
    expect(screen.getByTestId("plan-team-reason").textContent).toBe(
      "One dev is enough for one screen.",
    );
    // A medium plan is planned by the Tech Lead alone.
    expect(screen.queryByText("Coordinador")).toBeNull();
    expect(screen.getByText("Tech Lead")).toBeTruthy();
  });

  it("asks for the plan again at the other level", async () => {
    const onChanged = vi.fn(async () => {});
    renderWithProviders(
      <PlanLevelSection
        backlog={plan()}
        level="medium"
        threadId="t1"
        editable
        onChanged={onChanged}
      />,
    );
    fireEvent.click(screen.getByTestId("plan-level-change"));
    await waitFor(() => expect(onChanged).toHaveBeenCalled());
    expect(
      fake.requests.find((request) => request.method === "thread.plan_level")
        ?.params,
    ).toEqual({ threadId: "t1", version: 3, level: "large" });
  });

  it("offers no change once the plan cannot be edited", () => {
    renderWithProviders(
      <PlanLevelSection
        backlog={plan({ level: "large" })}
        level="large"
        threadId="t1"
        editable={false}
        onChanged={async () => {}}
      />,
    );
    expect(screen.queryByTestId("plan-level-change")).toBeNull();
    expect(screen.getByText("Coordinador")).toBeTruthy();
  });
});

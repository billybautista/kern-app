import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { Backlog, PlanAgentInfo } from "protocol-ts";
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
import { PlanSeats } from "./PlanSeats";

let fake: FakeKerndClient;

beforeEach(() => {
  fake = createFakeKerndClient();
  setKerndClientForTests(fake);
});

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function agent(id: string, name: string, role: PlanAgentInfo["role"]) {
  return {
    id,
    name,
    role,
    specialty: "",
    modelChain: [{ providerId: "claude" }],
    modelsChanged: false,
    agentRules: [],
    projectRules: [],
    sessionRules: [],
  } satisfies PlanAgentInfo;
}

function plan(overrides: Partial<Backlog> = {}): Backlog {
  return {
    threadId: "t1",
    version: 4,
    items: [],
    createdAt: "2026-12-11T00:00:00Z",
    level: "large",
    team: [
      agent("a-coord", "Coordinador", "pm"),
      agent("a-tl", "Tech Lead", "tech_lead"),
      agent("a-dev", "Dev", "dev"),
    ],
    seats: [
      {
        id: "tech-lead",
        agentId: "a-tl",
        role: "tech_lead",
        label: "Tech Lead",
      },
      { id: "dev-1", agentId: "a-dev", role: "dev", label: "Dev 1" },
      { id: "dev-2", agentId: "a-dev", role: "dev", label: "Dev 2" },
    ],
    ...overrides,
  } as Backlog;
}

function seatChanges() {
  return fake.requests
    .filter((request) => request.method === "thread.plan_seat")
    .map((request) => request.params);
}

describe("PlanSeats", () => {
  it("shows the Coordinator of a large plan and every seat", () => {
    renderWithProviders(
      <PlanSeats
        backlog={plan()}
        threadId="t1"
        editable={false}
        onChanged={async () => {}}
      />,
    );
    const seats = screen
      .getAllByTestId("plan-seat")
      .map((seat) => seat.dataset.seat);
    expect(seats).toEqual(["coordinator", "tech-lead", "dev-1", "dev-2"]);
    // Nothing to edit once the plan cannot change.
    expect(screen.queryByTestId("plan-seat-add")).toBeNull();
    expect(screen.queryByTestId("plan-seat-remove")).toBeNull();
  });

  it("adds a dev and removes one", async () => {
    const onChanged = vi.fn(async () => {});
    renderWithProviders(
      <PlanSeats
        backlog={plan()}
        threadId="t1"
        editable
        onChanged={onChanged}
      />,
    );
    fireEvent.click(screen.getByTestId("plan-seat-add"));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Sacar a Dev 2" }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(2));
    expect(seatChanges()).toEqual([
      { threadId: "t1", version: 4, change: { type: "add", agentId: "a-dev" } },
      {
        threadId: "t1",
        version: 4,
        change: { type: "remove", seatId: "dev-2" },
      },
    ]);
  });

  it("keeps the last dev and the Tech Lead", () => {
    renderWithProviders(
      <PlanSeats
        backlog={plan({
          level: "medium",
          seats: [
            {
              id: "tech-lead",
              agentId: "a-tl",
              role: "tech_lead",
              label: "Tech Lead",
            },
            { id: "dev-1", agentId: "a-dev", role: "dev", label: "Dev" },
          ],
        })}
        threadId="t1"
        editable
        onChanged={async () => {}}
      />,
    );
    expect(screen.queryByTestId("plan-seat-remove")).toBeNull();
    // A medium plan does not show the Coordinator.
    expect(
      screen.getAllByTestId("plan-seat").map((seat) => seat.dataset.seat),
    ).toEqual(["tech-lead", "dev-1"]);
  });
});

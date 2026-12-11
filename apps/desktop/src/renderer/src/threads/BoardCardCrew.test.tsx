import { cleanup, screen } from "@testing-library/react";
import type { BoardCard, BoardCrewMember } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { BoardCardCrew } from "./BoardCardCrew";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function card(crew: BoardCrewMember[]): BoardCard {
  return {
    threadId: "t1",
    feature: {
      id: "f1",
      title: "Modelo de datos",
      status: "running",
      currentStep: "developer",
      createdAt: "2026-12-11T10:00:00.000Z",
      updatedAt: "2026-12-11T10:00:00.000Z",
    } as BoardCard["feature"],
    column: "in_progress",
    crew,
    repoIds: [],
    subtasksDone: 0,
    subtasksTotal: 0,
  };
}

describe("BoardCardCrew", () => {
  it("shows each agent of the task with how far it is", () => {
    renderWithProviders(
      <BoardCardCrew
        card={card([
          {
            stepId: "architect",
            name: "Tech Lead",
            provider: "claude",
            state: "done",
          },
          {
            stepId: "developer",
            name: "Ana",
            provider: "claude",
            state: "working",
          },
          {
            stepId: "reviewer",
            name: "Beto",
            provider: "codex",
            state: "waiting",
          },
        ])}
      />,
    );
    const members = screen.getAllByTestId("board-card-crew-member");
    expect(members.map((member) => member.dataset.state)).toEqual([
      "done",
      "working",
      "waiting",
    ]);
    expect(screen.getByText(/^Ana · .* · trabajando$/)).toBeTruthy();
    expect(screen.getByText(/^Tech Lead · .* · terminó$/)).toBeTruthy();
    const avatars = members.map((member) =>
      member.querySelector("[data-role]")?.getAttribute("data-role"),
    );
    expect(avatars).toEqual(["architect", "developer", "reviewer"]);
  });

  it("shows nothing for a task without a workflow", () => {
    renderWithProviders(<BoardCardCrew card={card([])} />);
    expect(screen.queryByTestId("board-card-crew")).toBeNull();
  });
});

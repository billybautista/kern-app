import { cleanup, screen, waitFor } from "@testing-library/react";
import type { CoordinatorNoticeItem, HumanTaskItem } from "protocol-ts";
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
import {
  CoordinatorNotices,
  parseCoordinatorNotices,
} from "./CoordinatorNotices";

let fake: FakeKerndClient;

beforeEach(() => {
  fake = createFakeKerndClient();
  setKerndClientForTests(fake);
});

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const items: CoordinatorNoticeItem[] = [
  {
    key: "pr:a",
    notice: {
      type: "pull_request_open",
      task: "Reporte",
      urls: ["https://example.test/pr/1"],
    },
  },
  { key: "halfway:4", notice: { type: "halfway", finished: 2, total: 4 } },
  {
    key: "blocked:b",
    notice: { type: "blocked", task: "Login", failed: false },
  },
  {
    key: "model:c",
    notice: {
      type: "model_changed",
      task: "API",
      agent: "Dev 1",
      from: "claude (opus)",
      to: "codex (fast)",
    },
  },
  { key: "all_done:4", notice: { type: "all_done", total: 4 } },
];

describe("parseCoordinatorNotices", () => {
  it("reads only the messages that carry notices", () => {
    expect(
      parseCoordinatorNotices(`[kern:notice]${JSON.stringify(items)}`),
    ).toEqual(items);
    expect(parseCoordinatorNotices("Hola")).toBeNull();
    expect(parseCoordinatorNotices("[kern:notice] not json")).toBeNull();
  });
});

describe("CoordinatorNotices", () => {
  it("tells each fact in one line", () => {
    renderWithProviders(
      <CoordinatorNotices items={items} onOpenFeature={null} />,
    );
    const lines = screen
      .getAllByTestId("coordinator-notice")
      .map((line) => line.textContent);
    expect(lines).toEqual([
      "«Reporte» tiene su PR listo para mergear: ver PR",
      "Vamos por la mitad: 2 de 4 tasks terminaron su trabajo.",
      "«Login» se bloqueó. Abrila para ver qué necesita.",
      "Dev 1 sigue «API» con codex (fast): claude (opus) no puede correr ahora.",
      "Listo: las 4 tasks están hechas.",
    ]);
    expect(
      screen.getByRole("link", { name: "ver PR" }).getAttribute("href"),
    ).toBe("https://example.test/pr/1");
  });

  it("shows the decision a task waits for while it waits", async () => {
    const task: HumanTaskItem = {
      id: "h1",
      featureId: "f1",
      step: "developer",
      kind: "question",
      title: "¿Qué puerto?",
      instructionsMd: "El dev necesita saber el puerto.",
      options: [],
      expectedResponse: "text",
      status: "pending",
      createdAt: "2026-12-11T00:00:00Z",
    };
    const request = fake.request.bind(fake);
    vi.spyOn(fake, "request").mockImplementation(((
      method: string,
      params: unknown,
    ) =>
      method === "inbox.list"
        ? Promise.resolve({ tasks: [task] })
        : request(method as never, params as never)) as typeof fake.request);
    renderWithProviders(
      <CoordinatorNotices
        items={[
          {
            key: "ask:h1",
            notice: {
              type: "needs_you",
              task: "API",
              featureId: "f1",
              taskId: "h1",
              ask: "¿Qué puerto?",
            },
          },
        ]}
        onOpenFeature={() => {}}
      />,
    );
    expect(screen.getByTestId("coordinator-notice").textContent).toContain(
      "«API» necesita una respuesta tuya: ¿Qué puerto?",
    );
    await waitFor(() =>
      expect(screen.getByText("El dev necesita saber el puerto.")).toBeTruthy(),
    );
  });
});

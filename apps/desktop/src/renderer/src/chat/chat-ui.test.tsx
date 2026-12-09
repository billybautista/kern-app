import {
  act,
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { ChatMessage, ChatSummary, WorkspaceDetail } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { type FakeKerndClient, makeProvider } from "../testing/fake-kernd";
import {
  renderShellWithFakeKernd,
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { PASTE_TEXT_LIMIT_BYTES } from "./attachments";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const NOW = "2026-01-01T00:00:00.000Z";

function workspace(): WorkspaceDetail {
  return {
    id: "ws-1",
    name: "Proyecto Demo",
    rootPath: "/tmp/demo",
    agentIdleTimeoutSeconds: 600,
    repositories: [
      {
        id: "repo-1",
        workspaceId: "ws-1",
        name: "sample-repo",
        path: "/tmp/demo",
        stack: "node",
        packageManager: "pnpm",
        commands: {},
        port: null,
        envFiles: [],
        createdAt: NOW,
        updatedAt: NOW,
      },
    ],
    createdAt: NOW,
    updatedAt: NOW,
  };
}

function provider() {
  return makeProvider({
    id: "codex",
    name: "Codex",
    models: [
      { id: "gpt-default", name: "GPT Default", isDefault: true, efforts: [] },
      {
        id: "gpt-fast",
        name: "GPT Fast",
        isDefault: false,
        efforts: ["low", "high"],
      },
    ],
  });
}

function summary(overrides: Partial<ChatSummary> = {}): ChatSummary {
  return {
    id: "chat-seed",
    workspaceId: "ws-1",
    repoId: "repo-1",
    provider: "codex",
    model: "gpt-fast",
    permission: "write_worktree",
    status: "idle",
    title: "Chat sembrado",
    workingDir: "/tmp/demo",
    createdAt: NOW,
    updatedAt: NOW,
    ...overrides,
  };
}

function message(
  id: string,
  seq: number,
  text: string,
  role: ChatMessage["role"] = "assistant",
): ChatMessage {
  return {
    id,
    seq,
    role,
    text,
    state: "final",
    createdAt: NOW,
  };
}

function renderChat(seed?: { chat: ChatSummary; messages: ChatMessage[] }[]) {
  const view = renderShellWithFakeKernd({
    providers: [provider()],
    workspaces: [workspace()],
  });
  for (const item of seed ?? []) {
    view.fake.seedChat(item.chat, item.messages);
  }
  return view;
}

async function openNewChat(): Promise<HTMLElement> {
  fireEvent.click(await screen.findByTestId("sidebar-home"));
  return screen.findByTestId("composer-chat-textarea");
}

async function choose(label: string, optionName: string): Promise<void> {
  const combo = screen.getByRole("combobox", { name: label });
  fireEvent.click(combo);
  const option = await screen.findByRole("option", { name: optionName });
  fireEvent.click(option);
}

function requests(fake: FakeKerndClient, method: string) {
  return fake.requests.filter((request) => request.method === method);
}

describe("composer and chat session", () => {
  it("creates one chat with the chosen configuration and sends the text once @AC-3", async () => {
    const { fake } = renderChat();
    const textarea = await openNewChat();
    const picker = screen.getByTestId("composer-model");
    expect(picker.textContent).toContain("GPT Default");
    fireEvent.click(picker);
    fireEvent.click(await screen.findByRole("button", { name: "GPT Fast" }));
    fireEvent.click(screen.getByRole("button", { name: "Alto" }));
    expect(picker.textContent).toContain("GPT FastAlto");
    fireEvent.click(picker);
    await choose("Repositorio", "sample-repo");
    await choose("Permisos", "Escribir en worktree");
    fireEvent.change(textarea, { target: { value: "Primer mensaje" } });
    fireEvent.keyDown(textarea, { key: "Enter" });

    await waitFor(() => {
      expect(requests(fake, "chat.create")).toHaveLength(1);
      expect(requests(fake, "chat.send")).toHaveLength(1);
    });
    expect(requests(fake, "chat.create")[0]?.params).toMatchObject({
      workspaceId: "ws-1",
      repoId: "repo-1",
      provider: "codex",
      model: "gpt-fast",
      effort: "high",
      permission: "write_worktree",
    });
    expect(requests(fake, "chat.send")[0]?.params).toMatchObject({
      text: "Primer mensaje",
    });
    expect(fake.activeTopics.has("chat:chat-1")).toBe(true);
  });

  it("offers only read-only without a repository and shows the stored configuration @AC-3", async () => {
    const { fake } = renderChat([
      {
        chat: summary(),
        messages: [message("m1", 1, "Historial guardado", "user")],
      },
    ]);
    const textarea = await openNewChat();
    fireEvent.click(screen.getByRole("combobox", { name: "Permisos" }));
    expect(
      await screen.findByRole("option", { name: "Solo lectura" }),
    ).toBeTruthy();
    expect(
      screen.queryByRole("option", { name: "Escribir en worktree" }),
    ).toBeNull();
    fireEvent.keyDown(textarea, { key: "Escape" });

    fireEvent.click(await screen.findByTestId("sidebar-thread"));
    const config = await screen.findByTestId("composer-existing-config");
    expect(config.textContent).toContain("Codex");
    expect(config.textContent).toContain("GPT Fast");
    expect(config.textContent).toContain("sample-repo");
    expect(config.textContent).toContain("Escribir en worktree");
    expect(screen.queryByTestId("composer-model")).toBeNull();
    expect(
      fake.requests.some((request) => request.method === "chat.create"),
    ).toBe(false);
  });

  it("sends with Enter only, and not while composing or with Shift @AC-4", async () => {
    const { fake } = renderChat();
    const textarea = await openNewChat();
    fireEvent.change(textarea, { target: { value: "Borrador" } });

    const shift = new KeyboardEvent("keydown", {
      key: "Enter",
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    textarea.dispatchEvent(shift);
    expect(shift.defaultPrevented).toBe(false);
    expect(requests(fake, "chat.send")).toHaveLength(0);

    const composing = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(composing, "keyCode", { value: 229 });
    textarea.dispatchEvent(composing);
    expect(requests(fake, "chat.send")).toHaveLength(0);

    fireEvent.keyDown(textarea, { key: "Enter" });
    await waitFor(() => {
      expect(requests(fake, "chat.send")).toHaveLength(1);
    });
  });

  it("turns an oversized multibyte paste into a removable text attachment and blocks binary files @AC-5", async () => {
    const { fake } = renderChat();
    const textarea = (await openNewChat()) as HTMLTextAreaElement;
    const exact = "á".repeat(PASTE_TEXT_LIMIT_BYTES / 2);
    const exactEvent = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(exactEvent, "clipboardData", {
      value: { getData: () => exact, files: [] },
    });
    textarea.dispatchEvent(exactEvent);
    expect(exactEvent.defaultPrevented).toBe(false);
    expect(screen.queryByTestId("composer-attachment")).toBeNull();

    const oversized = `${exact}á`;
    const largeEvent = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(largeEvent, "clipboardData", {
      value: { getData: () => oversized, files: [] },
    });
    textarea.dispatchEvent(largeEvent);
    expect(largeEvent.defaultPrevented).toBe(true);
    expect(textarea.value).not.toContain(oversized);
    const pasted = await screen.findByTestId("composer-attachment");
    expect(pasted.textContent).toContain("Se envía como texto");

    const image = new File([new Uint8Array([1, 2, 3])], "foto.png", {
      type: "image/png",
    });
    fireEvent.drop(textarea, { dataTransfer: { files: [image] } });
    await waitFor(() => {
      expect(screen.getAllByTestId("composer-attachment").length).toBe(2);
    });
    expect(screen.getByRole("alert").textContent).toContain("foto.png");
    fireEvent.change(textarea, { target: { value: "Con texto" } });
    fireEvent.keyDown(textarea, { key: "Enter" });
    expect(requests(fake, "chat.send")).toHaveLength(0);

    fireEvent.click(
      screen.getByRole("button", { name: "Quitar adjunto foto.png" }),
    );
    const notes = new File(["cuerpo de notas"], "notas.txt", {
      type: "text/plain",
    });
    const input = screen.getByTestId("composer-file-input") as HTMLInputElement;
    Object.defineProperty(input, "files", {
      configurable: true,
      value: [notes],
    });
    fireEvent.change(input);
    await screen.findByText(/notas.txt/);
    fireEvent.keyDown(screen.getByTestId("composer-chat-textarea"), {
      key: "Enter",
    });
    await waitFor(() => {
      expect(requests(fake, "chat.send")).toHaveLength(1);
    });
    const sent = requests(fake, "chat.send")[0]?.params as { text: string };
    expect(sent.text).toContain("Con texto");
    expect(sent.text).toContain(oversized);
    expect(sent.text).toContain("cuerpo de notas");
    expect(sent.text).not.toContain("foto.png");
  });

  it("runs a slash command from the keyboard and keeps a manual @ path @AC-6", async () => {
    const { fake } = renderChat();
    const textarea = (await openNewChat()) as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: "/claro" } });
    const menu = await screen.findByRole("listbox", {
      name: "Comandos disponibles",
    });
    expect(
      within(menu).getByRole("option", { name: "Usar tema claro" }),
    ).toBeTruthy();
    fireEvent.keyDown(textarea, { key: "Enter" });
    await waitFor(() => {
      expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    });
    expect(requests(fake, "chat.create")).toHaveLength(0);

    fireEvent.change(textarea, { target: { value: "/" } });
    expect(
      screen.getByRole("listbox", { name: "Comandos disponibles" }),
    ).toBeTruthy();
    fireEvent.keyDown(textarea, { key: "Escape" });
    expect(
      screen.queryByRole("listbox", { name: "Comandos disponibles" }),
    ).toBeNull();

    fireEvent.change(textarea, { target: { value: "@src/App.tsx" } });
    const mention = await screen.findByRole("listbox", {
      name: "Mención de ruta de archivo",
    });
    expect(mention.textContent).toContain("aún no está disponible");
    fireEvent.keyDown(textarea, { key: "Enter" });
    expect(textarea.value).toBe("@src/App.tsx");
    expect(requests(fake, "chat.send")).toHaveLength(0);
    expect(
      screen.queryByRole("listbox", { name: "Mención de ruta de archivo" }),
    ).toBeNull();
  });

  it("archives a chat from the sidebar and keeps a read-only history after reload @AC-7", async () => {
    const seeded = summary({ id: "chat-live", title: "Conversación viva" });
    const { view } = renderChat([
      {
        chat: seeded,
        messages: [message("m1", 1, "Texto persistido", "user")],
      },
    ]);
    fireEvent.click(
      await screen.findByRole("button", { name: "Conversación viva" }),
    );
    expect(await screen.findByText("Texto persistido")).toBeTruthy();
    fireEvent.click(
      screen.getByRole("button", { name: "Archivar Conversación viva" }),
    );
    await waitFor(() => {
      expect(
        screen.queryByRole("button", { name: "Conversación viva" }),
      ).toBeNull();
    });
    expect(
      await screen.findByText(
        "Esta sesión está archivada. Su historial es de solo lectura.",
      ),
    ).toBeTruthy();
    const archivedComposer = screen.getByTestId(
      "composer-chat-textarea",
    ) as HTMLTextAreaElement;
    expect(archivedComposer.disabled).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "Archivados" }));
    expect(
      await screen.findByRole("button", { name: "Conversación viva" }),
    ).toBeTruthy();
    view.unmount();
    renderWithProviders(<App />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Conversación viva" }),
    );
    expect(await screen.findByText("Texto persistido")).toBeTruthy();
    expect(
      screen.getByText(
        "Esta sesión está archivada. Su historial es de solo lectura.",
      ),
    ).toBeTruthy();
  });

  it("paginates older messages, ignores other chats, and clears stale live fragments on reconnect @AC-8", async () => {
    const messages: ChatMessage[] = [];
    for (let seq = 1; seq <= 201; seq += 1) {
      messages.push(
        message(
          `m-${seq}`,
          seq,
          `cuerpo-${seq}`,
          seq % 2 === 0 ? "assistant" : "user",
        ),
      );
    }
    const { fake } = renderChat([
      { chat: summary({ id: "chat-long", title: "Largo" }), messages },
      {
        chat: summary({ id: "chat-other", title: "Otro" }),
        messages: [message("other-1", 1, "ajeno", "user")],
      },
    ]);
    fireEvent.click(await screen.findByRole("button", { name: "Largo" }));
    const scroller = await screen.findByTestId("chat-scroll-container");
    await waitFor(() => {
      expect(scroller.getAttribute("data-history-count")).toBe("200");
      expect(scroller.getAttribute("data-history-first-seq")).toBe("2");
      expect(scroller.getAttribute("data-history-last-seq")).toBe("201");
    });
    fireEvent.click(screen.getByTestId("chat-load-older-button"));
    await waitFor(() => {
      expect(scroller.getAttribute("data-history-count")).toBe("201");
      expect(scroller.getAttribute("data-history-first-seq")).toBe("1");
    });

    const chatId = screen.getByTestId("chat-view").getAttribute("data-chat-id");
    fake.emit("chat.event", {
      chatId: "chat-other",
      seq: 1,
      event: { type: "message_delta", text: "no debe verse" },
    });
    fake.emit("chat.event", {
      chatId: chatId ?? "",
      seq: null,
      event: { type: "message_delta", text: "delta vivo" },
    });
    expect(await screen.findByTestId("chat-streaming-draft")).toHaveProperty(
      "textContent",
      expect.stringContaining("delta vivo"),
    );
    expect(screen.queryByText("no debe verse")).toBeNull();

    fake.setStatus("reconnecting");
    fake.setStatus("connected");
    await waitFor(() => {
      expect(screen.queryByTestId("chat-streaming-draft")).toBeNull();
    });
    expect(
      screen.getByText(/fragmentos y eventos de ejecución previos/),
    ).toBeTruthy();
    expect(scroller.getAttribute("data-history-count")).toBe("201");
  });

  it("does not append a buffered delta after the turn completes @AC-1", async () => {
    const { fake } = renderChat([
      {
        chat: summary({ id: "chat-race", title: "Carrera" }),
        messages: [message("race", 1, "hola", "user")],
      },
    ]);
    fireEvent.click(await screen.findByRole("button", { name: "Carrera" }));
    expect(await screen.findByText("hola")).toBeTruthy();
    const chatId =
      screen.getByTestId("chat-view").getAttribute("data-chat-id") ?? "";
    // Both deltas and the completion arrive before the next animation frame.
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: { type: "message_delta", text: "Working... " },
    });
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: { type: "message_delta", text: "Steer applied." },
    });
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: {
        type: "turn_completed",
        sessionId: "s-1",
        finalText: "Working... Steer applied.",
      },
    });
    const draft = await screen.findByTestId("chat-streaming-draft");
    await new Promise((resolve) => setTimeout(resolve, 50));
    const text = draft.textContent ?? "";
    expect(text.split("Working...").length - 1).toBe(1);
    expect(text.split("Steer applied.").length - 1).toBe(1);
  });

  it("does not flush a buffered delta into the chat opened afterwards @AC-8", async () => {
    const queued = new Map<number, FrameRequestCallback>();
    let nextFrame = 1;
    const realRequest = window.requestAnimationFrame;
    const realCancel = window.cancelAnimationFrame;
    window.requestAnimationFrame = (callback) => {
      const id = nextFrame;
      nextFrame += 1;
      queued.set(id, callback);
      return id;
    };
    window.cancelAnimationFrame = (id) => {
      queued.delete(id);
    };
    try {
      const { fake } = renderChat([
        {
          chat: summary({ id: "chat-a", title: "Chat A" }),
          messages: [message("a", 1, "texto-alfa", "user")],
        },
        {
          chat: summary({
            id: "chat-b",
            title: "Chat B",
            updatedAt: "2026-01-02T00:00:00.000Z",
          }),
          messages: [message("b", 1, "texto-beta", "user")],
        },
      ]);
      fireEvent.click(await screen.findByRole("button", { name: "Chat A" }));
      expect(await screen.findByText("texto-alfa")).toBeTruthy();
      const queuedBeforeEmit = new Set(queued.keys());
      fake.emit("chat.event", {
        chatId: "chat-a",
        seq: null,
        event: { type: "message_delta", text: "fragmento-ajeno" },
      });
      const staleFrames = [...queued.entries()]
        .filter(([id]) => !queuedBeforeEmit.has(id))
        .map(([, callback]) => callback);
      expect(staleFrames.length).toBeGreaterThan(0);
      fireEvent.click(screen.getByRole("button", { name: "Chat B" }));
      expect(await screen.findByText("texto-beta")).toBeTruthy();
      await act(async () => {
        for (const callback of staleFrames) {
          callback(0);
        }
        for (const callback of queued.values()) {
          callback(0);
        }
      });
      expect(screen.queryByText("fragmento-ajeno")).toBeNull();
      expect(screen.queryByTestId("chat-streaming-draft")).toBeNull();
    } finally {
      window.requestAnimationFrame = realRequest;
      window.cancelAnimationFrame = realCancel;
    }
  });

  it("drops a stale page when the user opens another chat before it returns @AC-8", async () => {
    const { fake } = renderChat([
      {
        chat: summary({ id: "chat-a", title: "Chat A" }),
        messages: [message("a", 1, "texto-alfa", "user")],
      },
      {
        chat: summary({
          id: "chat-b",
          title: "Chat B",
          updatedAt: "2026-01-02T00:00:00.000Z",
        }),
        messages: [message("b", 1, "texto-beta", "user")],
      },
    ]);
    await screen.findByRole("button", { name: "Chat A" });
    fake.holdMethod("chat.get");
    fireEvent.click(screen.getByRole("button", { name: "Chat A" }));
    fireEvent.click(screen.getByRole("button", { name: "Chat B" }));
    fake.releaseMethod("chat.get");
    expect(await screen.findByText("texto-beta")).toBeTruthy();
    await waitFor(() => {
      expect(screen.queryByText("texto-alfa")).toBeNull();
    });
  });

  it("renders safe markdown, tools, files, and partial metrics @AC-9", async () => {
    const markdown = [
      "Texto **fuerte** y `inline`.",
      "",
      "```ts",
      "const value = 1;",
      "```",
      "",
      "[ok](https://example.com)",
      "",
      "[malo](javascript:alert(1))",
      "",
      "![pic](https://evil.test/a.png)",
      "",
      "<script>alert(1)</script>",
    ].join("\n");
    const { fake } = renderChat([
      {
        chat: summary({ id: "chat-md", title: "Markdown" }),
        messages: [message("md", 1, markdown)],
      },
    ]);
    fireEvent.click(await screen.findByRole("button", { name: "Markdown" }));
    expect(await screen.findByText("fuerte")).toBeTruthy();
    const code = document.querySelector("code.hljs");
    expect(code?.innerHTML).toContain("hljs-keyword");
    expect(document.querySelector("script")).toBeNull();
    expect(document.querySelector('a[href^="javascript:"]')).toBeNull();
    expect(document.querySelector("img")).toBeNull();
    expect(screen.getByText(/Imagen remota omitida/)).toBeTruthy();

    const chatId =
      screen.getByTestId("chat-view").getAttribute("data-chat-id") ?? "";
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: {
        type: "tool_started",
        callId: "call-1",
        name: "cargo test",
        input: { bin: "cargo" },
      },
    });
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: {
        type: "tool_finished",
        callId: "call-1",
        name: "cargo test",
        output: "ok",
        isError: false,
      },
    });
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: { type: "file_changed", path: "src/main.rs", kind: "modified" },
    });
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: {
        type: "usage",
        inputTokens: 12,
        outputTokens: null,
        costUsd: null,
      },
    });
    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: { type: "usage", inputTokens: 0, costUsd: 0 },
    });

    const detail = await screen.findByTestId("activity-detail");
    expect(detail.hasAttribute("open")).toBe(false);
    expect(
      screen.getByText("Herramientas usadas: 1 · Archivos tocados: 1"),
    ).toBeTruthy();
    detail.setAttribute("open", "");
    const toolButton = await screen.findByRole("button", {
      name: /cargo test/,
    });
    expect(toolButton.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toolButton);
    expect(toolButton.getAttribute("aria-expanded")).toBe("true");
    expect(
      screen.getByText((_, node) => {
        return (
          node?.tagName === "PRE" && (node.textContent?.includes("ok") ?? false)
        );
      }),
    ).toBeTruthy();
    fireEvent.keyDown(toolButton, { key: "Enter" });
    expect(toolButton.getAttribute("aria-expanded")).toBe("false");
    expect(screen.getByText("src/main.rs")).toBeTruthy();
    expect(screen.getByText("Modificado")).toBeTruthy();
    expect(screen.getByText("Entrada: 0")).toBeTruthy();
    expect(screen.getByText("Costo: USD 0")).toBeTruthy();
    expect(screen.getByText("Salida: No informado")).toBeTruthy();
    expect(screen.getByText("Caché lectura: No informado")).toBeTruthy();
  });

  it("denies the matching permission and shows a queued steer until history confirms it @AC-10", async () => {
    const { fake } = renderChat();
    const textarea = await openNewChat();
    fireEvent.change(textarea, { target: { value: "Arrancar" } });
    fireEvent.keyDown(textarea, { key: "Enter" });
    await screen.findByText("Arrancar");
    const chatId =
      screen.getByTestId("chat-view").getAttribute("data-chat-id") ?? "";

    fake.emit("chat.event", {
      chatId,
      seq: null,
      event: {
        type: "request",
        requestId: "req-9",
        kind: "permission",
        title: "Ejecutar cargo test",
        details: "tests del crate",
      },
    });
    const card = await screen.findByTestId("chat-permission-card");
    fake.failNextRespond();
    fireEvent.click(within(card).getByRole("button", { name: "Negar" }));
    await waitFor(() => {
      expect(requests(fake, "chat.respond")).toHaveLength(1);
    });
    expect(requests(fake, "chat.respond")[0]?.params).toMatchObject({
      chatId,
      requestId: "req-9",
      decision: "deny",
    });
    expect(within(card).getByRole("button", { name: "Negar" })).toBeTruthy();

    fireEvent.click(within(card).getByRole("button", { name: "Negar" }));
    await waitFor(() => {
      expect(card.textContent).toContain("Negado");
    });
    expect(requests(fake, "chat.respond")[1]?.params).toMatchObject({
      requestId: "req-9",
      decision: "deny",
    });

    fake.setSteerDelivery("queued");
    const steerBox = screen.getByTestId("composer-chat-textarea");
    fireEvent.change(steerBox, { target: { value: "Seguí con los bordes" } });
    fireEvent.keyDown(steerBox, { key: "Enter" });
    expect(await screen.findByTestId("chat-message-queued")).toBeTruthy();
    const steer = requests(fake, "chat.steer")[0]?.params as {
      text: string;
    };
    expect(steer.text).toBe("Seguí con los bordes");
    const steerResultId = `msg-${chatId}-2`;
    fake.setMessageState(chatId, steerResultId, "sent");
    fake.emit("chat.updated", {
      chat: {
        ...summary({ id: chatId, status: "running", title: "Arrancar" }),
      },
    });
    await waitFor(() => {
      expect(screen.queryByTestId("chat-message-queued")).toBeNull();
    });
  });

  it("keeps the draft when the connection drops and does not resend or duplicate a confirmed chat @AC-11", async () => {
    const { fake } = renderChat();
    const textarea = (await openNewChat()) as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: "Mensaje incierto" } });
    fake.failNextWithConnectionLoss("chat.send", true);
    fireEvent.keyDown(textarea, { key: "Enter" });
    await waitFor(() => {
      expect(requests(fake, "chat.create")).toHaveLength(1);
      expect(requests(fake, "chat.send")).toHaveLength(1);
    });
    expect(textarea.value).toBe("Mensaje incierto");
    expect(
      screen.getByText(/conexión se interrumpió durante el envío/),
    ).toBeTruthy();
    fake.setStatus("connected");
    await waitFor(() => {
      expect(requests(fake, "chat.get").length).toBeGreaterThan(0);
    });
    expect(requests(fake, "chat.create")).toHaveLength(1);
    expect(requests(fake, "chat.send")).toHaveLength(1);
    expect(textarea.value).toBe("Mensaje incierto");

    cleanup();
    resetRendererTestState();
    const second = renderChat();
    const again = (await openNewChat()) as HTMLTextAreaElement;
    fireEvent.change(again, { target: { value: "Creación incierta" } });
    second.fake.failNextWithConnectionLoss("chat.create", true);
    fireEvent.keyDown(again, { key: "Enter" });
    await waitFor(() => {
      expect(requests(second.fake, "chat.create")).toHaveLength(1);
    });
    expect(requests(second.fake, "chat.send")).toHaveLength(0);
    expect(again.value).toBe("Creación incierta");
    second.fake.setStatus("connected");
    await waitFor(() => {
      expect(screen.getByTestId("chat-view").getAttribute("data-chat-id")).toBe(
        "chat-1",
      );
    });
    expect(requests(second.fake, "chat.create")).toHaveLength(1);
    expect(requests(second.fake, "chat.send")).toHaveLength(0);
    fireEvent.keyDown(again, { key: "Enter" });
    await waitFor(() => {
      expect(requests(second.fake, "chat.send")).toHaveLength(1);
    });
    expect(requests(second.fake, "chat.create")).toHaveLength(1);
  });

  it("creates the task of an open thread from its conversation", async () => {
    const { fake } = renderChat([
      {
        chat: summary({ title: "Conversación previa" }),
        messages: [message("m1", 1, "Lo que hablamos", "user")],
      },
    ]);
    fireEvent.click(await screen.findByTestId("sidebar-thread"));
    await screen.findByText("Lo que hablamos");
    // With a chat the button is hidden; Ctrl+Enter creates the task.
    expect(screen.queryByTestId("composer-create-task")).toBeNull();
    fireEvent.keyDown(screen.getByTestId("composer-chat-textarea"), {
      key: "Enter",
      ctrlKey: true,
    });
    expect(await screen.findByTestId("feature-focus")).toBeTruthy();
    expect(requests(fake, "thread.create_task")[0]?.params).toEqual({
      threadId: "thread-chat-seed",
      title: "Conversación previa",
      description: "",
    });
    const chat = screen.getByTestId("chat-view");
    const taskPanel = await screen.findByRole("complementary", {
      name: "Detalle de la task",
    });
    expect(chat.contains(screen.getByText("Lo que hablamos"))).toBe(true);
    expect(chat.contains(taskPanel)).toBe(false);
    expect(taskPanel.contains(screen.getByTestId("feature-focus"))).toBe(true);

    const draft = screen.getByTestId(
      "composer-chat-textarea",
    ) as HTMLTextAreaElement;
    fireEvent.change(draft, { target: { value: "Un mensaje nuevo" } });
    fireEvent.click(screen.getByRole("button", { name: "Cerrar detalle" }));
    expect(screen.queryByTestId("feature-focus")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Ver task" }));
    await screen.findByTestId("feature-focus");
    expect(draft.value).toBe("Un mensaje nuevo");
    expect(chat.contains(screen.getByText("Lo que hablamos"))).toBe(true);
  });

  it("goes back to a new thread when the stored chat is gone", async () => {
    window.localStorage.setItem(
      "kern.activeChatId",
      JSON.stringify("chat-borrado"),
    );
    renderChat();
    expect(
      await screen.findByRole("heading", { name: "¿Qué querés hacer?" }),
    ).toBeTruthy();
  });
});

describe("live activity of a chat turn", () => {
  it("shows the clock of the daemon, the summary and the plan, and ignores other turns", async () => {
    const { fake } = renderChat();
    const textarea = await openNewChat();
    fireEvent.change(textarea, { target: { value: "Mirá" } });
    fireEvent.keyDown(textarea, { key: "Enter" });
    await waitFor(() => {
      expect(requests(fake, "chat.send")).toHaveLength(1);
    });
    const clock = (turnId: string, elapsedSeconds: number) => ({
      chatId: "chat-1",
      turnId,
      startedAt: NOW,
      lastEventAt: NOW,
      elapsedSeconds,
      idleSeconds: 0,
    });
    const indicator = () => screen.queryByTestId("turn-indicator");

    act(() => {
      fake.emit("turn.activity", { ...clock("t1", 7), state: "running" });
    });
    expect(indicator()?.textContent).toBe("Trabajando · 7 s");

    act(() => {
      fake.emit("chat.event", {
        chatId: "chat-1",
        turnId: "t1",
        event: { type: "reasoning_delta", text: "Reviso." },
      });
      fake.emit("chat.event", {
        chatId: "chat-1",
        turnId: "t1",
        event: {
          type: "plan_updated",
          entries: [{ text: "Leer", status: "in_progress" }],
        },
      });
      fake.emit("chat.event", {
        chatId: "chat-1",
        turnId: "otro",
        event: { type: "reasoning_delta", text: "INTRUSO" },
      });
      fake.emit("turn.activity", { ...clock("otro", 99), state: "running" });
    });
    const reasoning = screen.getByTestId("reasoning-summary");
    expect(reasoning.hasAttribute("open")).toBe(false);
    expect(reasoning.textContent).toContain("Reviso.");
    expect(screen.getByTestId("turn-plan").textContent).toContain("Leer");
    expect(screen.queryByText(/INTRUSO/)).toBeNull();
    expect(indicator()?.textContent).toBe("Trabajando · 7 s");

    act(() => {
      fake.emit("turn.idle", { ...clock("t1", 130), idleSeconds: 120 });
    });
    expect(indicator()?.textContent).toBe("Sin actividad hace 2 min 0 s");

    act(() => {
      fake.emit("turn.activity", { ...clock("t1", 131), state: "finished" });
    });
    expect(indicator()).toBeNull();
  });
});

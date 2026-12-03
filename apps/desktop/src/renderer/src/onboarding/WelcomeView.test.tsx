import {
  act,
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { RpcRequestError } from "client";
import { ErrorCode } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import { makeProvider } from "../testing/fake-kernd";
import {
  renderShellWithFakeKernd,
  resetRendererTestState,
} from "../testing/render-app";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

describe("Onboarding WelcomeView @AC-4", () => {
  it("shows resolution instructions for unauthenticated and missing providers without exposing account data @AC-4", async () => {
    renderShellWithFakeKernd({
      providers: [
        makeProvider({
          id: "claude",
          name: "Claude Code",
          installed: true,
          version: "1.4.0",
          authenticated: "unauthenticated",
        }),
        makeProvider({
          id: "codex",
          name: "Codex",
          installed: false,
          version: null,
          authenticated: "unknown",
          statusNote: "binary_not_found",
        }),
      ],
    });

    const claudeRow = await screen.findByTestId("provider-row-claude");
    expect(within(claudeRow).getByText("Instalado")).toBeTruthy();
    expect(within(claudeRow).getByText("Sin sesión")).toBeTruthy();
    expect(claudeRow.textContent).toContain("claude login");
    expect(claudeRow.textContent).not.toContain("/usr/local");
    expect(claudeRow.textContent).not.toContain("@");

    const codexRow = screen.getByTestId("provider-row-codex");
    expect(
      within(codexRow).getAllByText("No instalado").length,
    ).toBeGreaterThan(0);
    expect(codexRow.textContent).toContain("Instalá Codex CLI");

    expect(screen.getAllByText("No verificado").length).toBe(2);
    expect(screen.getByText("git")).toBeTruthy();
    expect(screen.getByText("gh (GitHub CLI)")).toBeTruthy();
  });

  it("refreshes providers on button click and reacts to providers.changed notifications", async () => {
    const { fake } = renderShellWithFakeKernd({
      providers: [
        makeProvider({
          id: "claude",
          name: "Claude Code",
          installed: true,
          authenticated: "unauthenticated",
        }),
      ],
      refreshProviders: [
        makeProvider({
          id: "claude",
          name: "Claude Code",
          installed: true,
          authenticated: "authenticated",
        }),
      ],
    });

    const claudeRow = await screen.findByTestId("provider-row-claude");
    expect(within(claudeRow).getByText("Sin sesión")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Volver a chequear" }));

    await waitFor(() => {
      expect(
        fake.requests.some((req) => req.method === "providers.refresh"),
      ).toBe(true);
      expect(within(claudeRow).getByText("Listo")).toBeTruthy();
      expect(claudeRow.textContent).not.toContain("claude login");
    });

    // Also updates when providers.changed notification arrives
    act(() => {
      fake.emit("providers.changed", {
        providers: [
          makeProvider({
            id: "claude",
            name: "Claude Code",
            installed: true,
            authenticated: "unauthenticated",
          }),
        ],
        checkedAt: "2026-01-01T00:01:00Z",
      });
    });

    await waitFor(() => {
      expect(within(claudeRow).getByText("Sin sesión")).toBeTruthy();
    });
  });

  it("displays an i18n error with retry without leaking raw error text when providers.list fails", async () => {
    const { fake } = renderShellWithFakeKernd({
      providersError: new RpcRequestError(
        ErrorCode.InternalError,
        "RAW_INTERNAL_DETAIL_DO_NOT_SHOW",
      ),
    });

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(
      "No se pudo consultar el estado de los proveedores.",
    );
    expect(alert.textContent).not.toContain("RAW_INTERNAL_DETAIL_DO_NOT_SHOW");

    fake.setProvidersError(null);
    fake.setProviders([
      makeProvider({
        id: "claude",
        name: "Claude Code",
        installed: true,
        authenticated: "authenticated",
      }),
    ]);

    fireEvent.click(screen.getByRole("button", { name: "Reintentar" }));

    const claudeRow = await screen.findByTestId("provider-row-claude");
    expect(within(claudeRow).getByText("Listo")).toBeTruthy();
  });
});

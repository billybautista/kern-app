import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CliInstallStatus, KernApi } from "../../../shared/kern-api";
import { setKerndClientForTests } from "../kernd-connection";
import { setLocale } from "../state/locale-store";
import { createFakeKerndClient, makeProvider } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { CliInstallSection } from "./CliInstallSection";
import { DiagnosticsSection } from "./DiagnosticsSection";

const EXPORT_PATH =
  "/fake/data/diagnostics/kern-diagnostics-20260101-000000-000.txt";

afterEach(() => {
  cleanup();
  setLocale("es");
  resetRendererTestState();
});

function stubDesktop(api: Partial<KernApi>): void {
  Object.defineProperty(window, "kern", {
    configurable: true,
    value: api,
  });
}

describe("diagnostics section", () => {
  it("shows versions, paths, providers and feature counts", async () => {
    const fake = createFakeKerndClient({
      serverVersion: "1.2.3",
      providers: [makeProvider({ id: "claude", name: "Claude" })],
    });
    setKerndClientForTests(fake);
    renderWithProviders(<DiagnosticsSection />);

    expect(await screen.findByText("1.2.3")).toBeTruthy();
    expect(screen.getByText("/fake/data")).toBeTruthy();
    expect(screen.getByText("/fake/worktrees")).toBeTruthy();
    expect(screen.getByText("macos aarch64")).toBeTruthy();
    expect(screen.getByText(/Claude: instalado/)).toBeTruthy();
    expect(screen.getByText("En ejecución: 2")).toBeTruthy();
    const request = fake.requests.find(
      (entry) => entry.method === "diagnostics.get",
    );
    expect(request?.params).toEqual({ appVersion: "0.0.0" });
  });

  it("exports and, on the web, offers no way to reveal the file", async () => {
    const fake = createFakeKerndClient();
    setKerndClientForTests(fake);
    renderWithProviders(<DiagnosticsSection />);

    fireEvent.click(
      await screen.findByRole("button", { name: "Exportar diagnóstico" }),
    );

    expect(await screen.findByText(new RegExp(EXPORT_PATH))).toBeTruthy();
    expect(
      screen.queryByRole("button", { name: "Mostrar en Finder" }),
    ).toBeNull();
  });

  it("reveals the exported file through the main process on desktop", async () => {
    const reveal = vi.fn(async () => true);
    stubDesktop({ diagnostics: { reveal } });
    setKerndClientForTests(createFakeKerndClient());
    renderWithProviders(<DiagnosticsSection />);

    expect(
      screen.queryByRole("button", { name: "Mostrar en Finder" }),
    ).toBeNull();
    fireEvent.click(
      await screen.findByRole("button", { name: "Exportar diagnóstico" }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Mostrar en Finder" }),
    );

    await waitFor(() => {
      expect(reveal).toHaveBeenCalledWith(EXPORT_PATH);
    });
  });
});

describe("kern command section", () => {
  function stubCli(status: CliInstallStatus, installed: CliInstallStatus) {
    const install = vi.fn(async () => installed);
    stubDesktop({ cli: { getStatus: async () => status, install } });
    return install;
  }

  it("is hidden when there is no desktop app", () => {
    renderWithProviders(<CliInstallSection />);
    expect(screen.queryByText("Comando kern")).toBeNull();
  });

  it("installs and reports where", async () => {
    const install = stubCli(
      { state: "not_installed", linkPath: "/usr/local/bin/kern" },
      { state: "installed", linkPath: "/usr/local/bin/kern" },
    );
    renderWithProviders(<CliInstallSection />);

    fireEvent.click(
      await screen.findByRole("button", { name: "Instalar comando kern" }),
    );

    expect(
      await screen.findByText("Instalado en /usr/local/bin/kern."),
    ).toBeTruthy();
    expect(install).toHaveBeenCalledTimes(1);
  });

  it("says what uses the name and offers no install", async () => {
    stubCli(
      {
        state: "taken",
        linkPath: "/usr/local/bin/kern",
        by: "symlink",
        target: "/opt/other/kern",
      },
      { state: "unavailable" },
    );
    renderWithProviders(<CliInstallSection />);

    expect(
      await screen.findByText(
        "Ya hay un enlace kern en /usr/local/bin/kern que apunta a /opt/other/kern. No se tocó.",
      ),
    ).toBeTruthy();
    expect(
      screen.queryByRole("button", { name: "Instalar comando kern" }),
    ).toBeNull();
  });

  it("shows the command to run when the folder is not writable", async () => {
    stubCli(
      { state: "not_installed", linkPath: "/usr/local/bin/kern" },
      {
        state: "manual",
        linkPath: "/usr/local/bin/kern",
        command: "sudo ln -s '/app/kern' '/usr/local/bin/kern'",
      },
    );
    renderWithProviders(<CliInstallSection />);

    fireEvent.click(
      await screen.findByRole("button", { name: "Instalar comando kern" }),
    );

    expect(
      await screen.findByText("sudo ln -s '/app/kern' '/usr/local/bin/kern'"),
    ).toBeTruthy();
  });
});

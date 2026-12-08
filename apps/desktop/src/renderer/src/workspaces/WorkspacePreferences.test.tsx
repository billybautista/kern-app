import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { setKerndClientForTests } from "../kernd-connection";
import { setLocale } from "../state/locale-store";
import { createFakeKerndClient, makeProvider } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { WorkspacePreferences } from "./WorkspacePreferences";

afterEach(() => {
  cleanup();
  setLocale("es");
  resetRendererTestState();
});

describe("workspace role settings @AC-7", () => {
  it("saves a role and shows it again after reopening @AC-7", async () => {
    const fake = createFakeKerndClient({
      providers: [makeProvider({ id: "fake", name: "Fake" })],
    });
    setKerndClientForTests(fake);
    const first = renderWithProviders(
      <WorkspacePreferences workspaceId="ws-1" onOpenShortcuts={() => {}} />,
    );
    await screen.findByRole("button", { name: "Guardar roles" });
    fireEvent.click(screen.getByRole("button", { name: "Guardar roles" }));
    await waitFor(() => {
      expect(
        fake.requests.some((request) => request.method === "settings.update"),
      ).toBe(true);
    });
    first.unmount();

    renderWithProviders(
      <WorkspacePreferences workspaceId="ws-1" onOpenShortcuts={() => {}} />,
    );
    await waitFor(() => {
      const get = fake.requests.filter(
        (request) => request.method === "settings.get",
      );
      expect(get.length).toBeGreaterThan(1);
    });
    const saved = fake.requests.find(
      (request) => request.method === "settings.update",
    );
    expect(JSON.stringify(saved?.params)).toContain("fake");
  });

  it("switches the interface to English @AC-7", async () => {
    const fake = createFakeKerndClient({
      providers: [makeProvider({ id: "fake", name: "Fake" })],
    });
    setKerndClientForTests(fake);
    renderWithProviders(
      <I18nProvider>
        <WorkspacePreferences workspaceId="ws-1" onOpenShortcuts={() => {}} />
      </I18nProvider>,
    );
    const language = await screen.findByRole("combobox", { name: "Idioma" });
    fireEvent.click(language);
    fireEvent.click(await screen.findByRole("option", { name: "Inglés" }));
    expect(
      await screen.findByRole("button", { name: "Save roles" }),
    ).toBeTruthy();
  });
});

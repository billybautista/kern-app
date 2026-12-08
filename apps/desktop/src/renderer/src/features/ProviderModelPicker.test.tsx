import { cleanup, fireEvent, screen } from "@testing-library/react";
import type { ProviderInfo } from "protocol-ts";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setLocale } from "../state/locale-store";
import { makeProvider } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { type ModelChoice, ProviderModelPicker } from "./ProviderModelPicker";

afterEach(() => {
  cleanup();
  setLocale("es");
  resetRendererTestState();
});

const PROVIDERS: ProviderInfo[] = [
  makeProvider({
    id: "claude",
    name: "Claude",
    models: [
      { id: "sonnet", name: "Sonnet", isDefault: true, efforts: [] },
      { id: "opus", name: "Opus", isDefault: false, efforts: [] },
    ],
  }),
  makeProvider({ id: "codex", name: "Codex" }),
  makeProvider({ id: "gemini", name: "Gemini", installed: false }),
];

function renderPicker(
  value: ModelChoice | null,
  onChange: (value: ModelChoice | null) => void,
  noChoiceLabel?: string,
) {
  renderWithProviders(
    <ProviderModelPicker
      value={value}
      providers={PROVIDERS}
      onChange={onChange}
      providerAriaLabel="IA"
      modelAriaLabel="Modelo"
      noChoiceLabel={noChoiceLabel}
    />,
  );
}

describe("provider and model picker", () => {
  it("changes the provider and starts from its default model", async () => {
    const onChange = vi.fn();
    renderPicker({ provider: "claude", model: "opus" }, onChange);
    fireEvent.click(screen.getByRole("combobox", { name: "IA" }));
    fireEvent.click(await screen.findByRole("option", { name: "Codex" }));
    expect(onChange).toHaveBeenCalledWith({ provider: "codex", model: "" });
  });

  it("changes the model within the provider and goes back to its default", async () => {
    const onChange = vi.fn();
    renderPicker({ provider: "claude", model: "" }, onChange);
    fireEvent.click(screen.getByRole("combobox", { name: "Modelo" }));
    fireEvent.click(await screen.findByRole("option", { name: "Opus" }));
    expect(onChange).toHaveBeenLastCalledWith({
      provider: "claude",
      model: "opus",
    });
  });

  it("only offers installed providers", async () => {
    renderPicker({ provider: "claude", model: "" }, vi.fn());
    fireEvent.click(screen.getByRole("combobox", { name: "IA" }));
    const gemini = await screen.findByRole("option", {
      name: "Gemini (no instalado)",
    });
    expect(gemini.getAttribute("aria-disabled")).toBe("true");
    expect(
      screen
        .getByRole("option", { name: "Codex" })
        .getAttribute("aria-disabled"),
    ).toBeNull();
  });

  it("shows a provider that is gone as unavailable and keeps its model out of reach", () => {
    renderPicker({ provider: "ghost", model: "x-1" }, vi.fn());
    expect(screen.getByRole("combobox", { name: "IA" }).textContent).toContain(
      "ghost (no disponible)",
    );
    expect(
      screen.getByRole("combobox", { name: "Modelo" }).hasAttribute("disabled"),
    ).toBe(true);
  });

  it("clears the choice with the no-choice option and hides the model", async () => {
    const onChange = vi.fn();
    renderPicker(null, onChange, "El del agente");
    expect(screen.queryByRole("combobox", { name: "Modelo" })).toBeNull();
    expect(screen.getByRole("combobox", { name: "IA" }).textContent).toContain(
      "El del agente",
    );
    fireEvent.click(screen.getByRole("combobox", { name: "IA" }));
    fireEvent.click(await screen.findByRole("option", { name: "Claude" }));
    expect(onChange).toHaveBeenCalledWith({ provider: "claude", model: "" });
  });
});

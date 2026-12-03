import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Tabs } from "./Tabs";

afterEach(cleanup);

describe("Tabs @AC-1", () => {
  it("switches active panel with arrow keys @AC-1", async () => {
    render(
      <Tabs.Root defaultValue="resumen">
        <Tabs.List aria-label="Secciones">
          <Tabs.Trigger value="resumen">Resumen</Tabs.Trigger>
          <Tabs.Trigger value="detalle">Detalle</Tabs.Trigger>
        </Tabs.List>
        <Tabs.Content value="resumen">Contenido resumen</Tabs.Content>
        <Tabs.Content value="detalle">Contenido detalle</Tabs.Content>
      </Tabs.Root>,
    );

    expect(screen.getByText("Contenido resumen")).toBeTruthy();

    const firstTab = screen.getByRole("tab", { name: "Resumen" });
    const secondTab = screen.getByRole("tab", { name: "Detalle" });

    firstTab.focus();
    fireEvent.keyDown(firstTab, { key: "ArrowRight" });

    await waitFor(() => {
      expect(secondTab.getAttribute("aria-selected")).toBe("true");
      expect(screen.getByText("Contenido detalle")).toBeTruthy();
    });
  });
});

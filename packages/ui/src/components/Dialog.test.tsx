import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Button } from "./Button";
import { Dialog } from "./Dialog";

afterEach(cleanup);

describe("Dialog @AC-1", () => {
  it("opens, moves focus inside, closes with Escape, and restores focus to trigger @AC-1", async () => {
    render(
      <Dialog.Root>
        <Dialog.Trigger asChild>
          <Button>Abrir diálogo</Button>
        </Dialog.Trigger>
        <Dialog.Content>
          <Dialog.Title>Confirmar acción</Dialog.Title>
          <Dialog.Description>Detalle de la operación</Dialog.Description>
          <Dialog.Close asChild>
            <Button>Cerrar</Button>
          </Dialog.Close>
        </Dialog.Content>
      </Dialog.Root>,
    );

    const trigger = screen.getByRole("button", { name: "Abrir diálogo" });
    trigger.focus();
    fireEvent.click(trigger);

    const dialog = await screen.findByRole("dialog");
    expect(dialog.textContent).toContain("Confirmar acción");

    await waitFor(() => {
      expect(dialog.contains(document.activeElement)).toBe(true);
    });

    fireEvent.keyDown(document.activeElement ?? dialog, {
      key: "Escape",
      bubbles: true,
    });

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(document.activeElement).toBe(trigger);
    });
  });
});

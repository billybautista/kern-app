import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Button } from "./Button";
import { ToastProvider, useToast } from "./Toast";

afterEach(cleanup);

function ToastDemo() {
  const toast = useToast();
  return (
    <Button
      onClick={() =>
        toast.show({
          title: "Cambios guardados",
          description: "El workspace se actualizó",
          tone: "success",
        })
      }
    >
      Mostrar aviso
    </Button>
  );
}

describe("Toast @AC-1", () => {
  it("displays a status message and allows closing it @AC-1", async () => {
    render(
      <ToastProvider>
        <ToastDemo />
      </ToastProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Mostrar aviso" }));

    await waitFor(() => {
      const status = screen.getByRole("status");
      expect(status.textContent).toContain("Cambios guardados");
      expect(status.textContent).toContain("El workspace se actualizó");
    });

    fireEvent.click(screen.getByRole("button", { name: "Cerrar" }));

    await waitFor(() => {
      expect(screen.queryByRole("status")).toBeNull();
      expect(screen.queryByText("Cambios guardados")).toBeNull();
    });
  });
});

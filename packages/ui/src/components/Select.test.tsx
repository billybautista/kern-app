import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Select } from "./Select";

afterEach(cleanup);

describe("Select @AC-1", () => {
  it("navigates options with arrow keys and selects with Enter @AC-1", async () => {
    const onValueChange = vi.fn();

    render(
      <Select
        aria-label="Tema"
        defaultValue="dark"
        onValueChange={onValueChange}
        options={[
          { value: "dark", label: "Oscuro" },
          { value: "light", label: "Claro" },
          { value: "system", label: "Sistema" },
        ]}
      />,
    );

    const trigger = screen.getByRole("combobox", { name: "Tema" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });

    await screen.findByRole("listbox");
    const darkOption = screen.getByRole("option", { name: "Oscuro" });
    const lightOption = screen.getByRole("option", { name: "Claro" });

    await waitFor(() => {
      expect(document.activeElement).toBe(darkOption);
    });

    fireEvent.keyDown(darkOption, { key: "ArrowDown" });

    await waitFor(() => {
      expect(document.activeElement).toBe(lightOption);
    });

    fireEvent.keyDown(lightOption, { key: "Enter" });

    expect(onValueChange).toHaveBeenCalledWith("light");
  });
});

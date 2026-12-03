import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Input } from "./Input";

afterEach(cleanup);

describe("Input @AC-1", () => {
  it("propagates value, onChange, and aria-invalid @AC-1", () => {
    const onChange = vi.fn();
    render(
      <Input
        aria-label="Nombre"
        value="inicial"
        aria-invalid="true"
        onChange={onChange}
      />,
    );

    const input = screen.getByRole("textbox", {
      name: "Nombre",
    }) as HTMLInputElement;
    expect(input.value).toBe("inicial");
    expect(input.getAttribute("aria-invalid")).toBe("true");

    fireEvent.change(input, { target: { value: "nuevo" } });
    expect(onChange).toHaveBeenCalledTimes(1);
  });
});

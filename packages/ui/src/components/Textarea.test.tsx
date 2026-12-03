import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Textarea } from "./Textarea";

afterEach(cleanup);

describe("Textarea @AC-1", () => {
  it("propagates value, onChange, and aria-invalid @AC-1", () => {
    const onChange = vi.fn();
    render(
      <Textarea
        aria-label="Notas"
        value="texto"
        aria-invalid="true"
        onChange={onChange}
      />,
    );

    const field = screen.getByRole("textbox", {
      name: "Notas",
    }) as HTMLTextAreaElement;
    expect(field.value).toBe("texto");
    expect(field.getAttribute("aria-invalid")).toBe("true");

    fireEvent.change(field, { target: { value: "actualizado" } });
    expect(onChange).toHaveBeenCalledTimes(1);
  });
});

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Toggle } from "./Toggle";

afterEach(cleanup);

describe("Toggle @AC-1", () => {
  it("exposes aria-pressed and toggles it @AC-1", () => {
    render(<Toggle aria-label="Panel lateral">Panel</Toggle>);

    const toggle = screen.getByRole("button", { name: "Panel lateral" });
    expect(toggle.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-pressed")).toBe("true");

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
  });
});

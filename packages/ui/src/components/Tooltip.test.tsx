import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Button } from "./Button";
import { Tooltip, TooltipProvider } from "./Tooltip";

afterEach(cleanup);

describe("Tooltip @AC-1", () => {
  it("appears when the trigger receives focus @AC-1", async () => {
    render(
      <TooltipProvider delayDuration={0}>
        <Tooltip content="Atajo rápido">
          <Button>Ayuda</Button>
        </Tooltip>
      </TooltipProvider>,
    );

    const trigger = screen.getByRole("button", { name: "Ayuda" });
    fireEvent.focus(trigger);

    const tooltip = await screen.findByRole("tooltip");
    expect(tooltip.textContent).toContain("Atajo rápido");
  });
});

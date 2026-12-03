import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ResizablePanel } from "./ResizablePanel";

afterEach(cleanup);

function ControlledPanel({
  initialWidth = 320,
  onCommit,
}: {
  initialWidth?: number;
  onCommit: (width: number) => void;
}) {
  const [width, setWidth] = useState(initialWidth);
  return (
    <ResizablePanel
      side="right"
      width={width}
      minWidth={240}
      maxWidth={640}
      step={20}
      ariaLabel="Redimensionar panel"
      onWidthChange={(next) => {
        setWidth(next);
        onCommit(next);
      }}
    >
      <div>Contenido</div>
    </ResizablePanel>
  );
}

describe("ResizablePanel @AC-1", () => {
  it("exposes separator ARIA attributes and resizes with keyboard respecting bounds @AC-1", () => {
    const onCommit = vi.fn();
    render(<ControlledPanel onCommit={onCommit} />);

    const separator = screen.getByRole("separator", {
      name: "Redimensionar panel",
    });
    expect(separator.getAttribute("aria-orientation")).toBe("vertical");
    expect(separator.getAttribute("aria-valuenow")).toBe("320");
    expect(separator.getAttribute("aria-valuemin")).toBe("240");
    expect(separator.getAttribute("aria-valuemax")).toBe("640");

    separator.focus();
    fireEvent.keyDown(separator, { key: "ArrowLeft" });
    expect(onCommit).toHaveBeenLastCalledWith(340);
    expect(separator.getAttribute("aria-valuenow")).toBe("340");

    fireEvent.keyDown(separator, { key: "ArrowRight" });
    expect(onCommit).toHaveBeenLastCalledWith(320);

    fireEvent.keyDown(separator, { key: "Home" });
    expect(onCommit).toHaveBeenLastCalledWith(240);
    fireEvent.keyDown(separator, { key: "ArrowRight" });
    expect(onCommit).toHaveBeenLastCalledWith(240);

    fireEvent.keyDown(separator, { key: "End" });
    expect(onCommit).toHaveBeenLastCalledWith(640);
    fireEvent.keyDown(separator, { key: "ArrowLeft" });
    expect(onCommit).toHaveBeenLastCalledWith(640);
  });

  it("resizes via pointer drag and calls onWidthChange with final width @AC-1", () => {
    const onCommit = vi.fn();
    render(<ControlledPanel onCommit={onCommit} />);

    const separator = screen.getByRole("separator", {
      name: "Redimensionar panel",
    });

    fireEvent.pointerDown(separator, { button: 0, clientX: 500, pointerId: 1 });
    fireEvent.pointerMove(separator, { clientX: 400, pointerId: 1 });
    expect(separator.getAttribute("aria-valuenow")).toBe("420");
    expect(onCommit).not.toHaveBeenCalled();

    fireEvent.pointerUp(separator, { clientX: 400, pointerId: 1 });
    expect(onCommit).toHaveBeenCalledWith(420);
  });
});

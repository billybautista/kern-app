import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { TerminalPane } from "./TerminalPane";
import type { TerminalBackend } from "./terminal-backend";

afterEach(cleanup);

function fakeBackend(): TerminalBackend & { written: string[] } {
  return {
    written: [],
    open() {},
    write(text) {
      this.written.push(text);
    },
    reset() {
      this.written.push("RESET");
    },
    dispose() {},
    fit: () => ({ cols: 80, rows: 24 }),
    find() {},
    getSelection: () => "hola",
    focus() {},
  };
}

describe("terminal pane @AC-1 @AC-8", () => {
  it("writes hola into the terminal backend @AC-1", () => {
    const backend = fakeBackend();
    render(
      <TerminalPane
        text={"echo hola\r\nhola\r\n"}
        query=""
        readOnly={false}
        createBackend={() => backend}
      />,
    );
    expect(backend.written.join("")).toContain("hola");
  });

  it("resets the backend when the retained history is replaced @AC-8", () => {
    const backend = fakeBackend();
    const view = render(
      <TerminalPane
        text="old"
        query=""
        readOnly={false}
        createBackend={() => backend}
      />,
    );
    view.rerender(
      <TerminalPane
        text="trimmed"
        query=""
        readOnly
        createBackend={() => backend}
      />,
    );
    expect(backend.written).toContain("RESET");
    expect(backend.written.at(-1)).toBe("trimmed");
  });
});

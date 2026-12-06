import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { TerminalBackend } from "./terminal-backend";

/**
 * xterm.js with the WebGL renderer. If WebGL cannot start, the canvas
 * renderer that xterm already installed keeps drawing the session.
 */
export function createXtermBackend(): TerminalBackend {
  const term = new Terminal({
    cursorBlink: true,
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
    fontSize: 13,
    theme: {
      background: "#0f1115",
      foreground: "#e7e5e4",
    },
  });
  const fit = new FitAddon();
  const search = new SearchAddon();
  term.loadAddon(fit);
  term.loadAddon(search);
  let opened = false;

  return {
    open(element) {
      term.open(element);
      opened = true;
      try {
        const webgl = new WebglAddon();
        webgl.onContextLoss(() => {
          webgl.dispose();
        });
        term.loadAddon(webgl);
      } catch {
        // Canvas renderer remains active.
      }
      fit.fit();
    },
    write(text) {
      term.write(text);
    },
    reset() {
      term.reset();
    },
    dispose() {
      term.dispose();
    },
    fit() {
      if (!opened) {
        return null;
      }
      fit.fit();
      return { cols: term.cols, rows: term.rows };
    },
    find(query) {
      if (query.length > 0) {
        search.findNext(query);
      }
    },
    getSelection() {
      return term.getSelection();
    },
    focus() {
      term.focus();
    },
  };
}

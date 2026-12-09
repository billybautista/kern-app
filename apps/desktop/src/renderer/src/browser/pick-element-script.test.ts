import { describe, expect, it, vi } from "vitest";
import { PICK_ELEMENT_SCRIPT } from "../../../main/browser-picker-script";

// The script runs inside the page of the embedded browser; jsdom stands in for it.
function runPickScript(): Promise<unknown> {
  // biome-ignore lint/security/noGlobalEval: the script under test is meant to run in a page
  return window.eval(PICK_ELEMENT_SCRIPT) as Promise<unknown>;
}

describe("element picker script", () => {
  const FIXTURE = `<!doctype html><html><body>
    <main><section id="actions">
      <button class="primary" data-testid="save" style="color: red">Guardar</button>
      <button class="secondary">Cancelar</button>
    </section>
    <input id="token" type="password" value="hunter2">
    <script>window.secret = "sk-123"</script>
    </main></body></html>`;

  function pageWith(html: string) {
    document.body.innerHTML = html;
    return { window };
  }

  it("describes the clicked element: selector, html, styles and page", async () => {
    pageWith(FIXTURE);
    const picked = runPickScript();
    const button = window.document.querySelector(
      "[data-testid=save]",
    ) as HTMLElement;
    button.dispatchEvent(
      new window.MouseEvent("click", { bubbles: true, cancelable: true }),
    );
    const result = (await picked) as Record<string, unknown>;
    expect(result.selector).toBe('button[data-testid="save"]');
    expect(
      window.document.querySelectorAll(result.selector as string),
    ).toHaveLength(1);
    expect(result.tag).toBe("button");
    expect(result.text).toBe("Guardar");
    expect(result.html).toContain("Guardar");
    expect((result.styles as Record<string, string>).color).toBe(
      "rgb(255, 0, 0)",
    );
    expect(result.pageUrl).toBe(window.location.href);
    expect(window.document.querySelector("[data-kern-pick]")).toBeNull();
  });

  it("builds a unique selector for an element with no id or test id", async () => {
    pageWith(FIXTURE);
    const picked = runPickScript();
    window.document
      .querySelector("button.secondary")
      ?.dispatchEvent(
        new window.MouseEvent("click", { bubbles: true, cancelable: true }),
      );
    const result = (await picked) as { selector: string };
    expect(window.document.querySelectorAll(result.selector)).toHaveLength(1);
    expect(window.document.querySelector(result.selector)?.textContent).toBe(
      "Cancelar",
    );
  });

  it("never captures what a field holds or what a script says", async () => {
    pageWith(FIXTURE);
    const picked = runPickScript();
    window.document
      .querySelector("main")
      ?.dispatchEvent(
        new window.MouseEvent("click", { bubbles: true, cancelable: true }),
      );
    const result = (await picked) as { html: string };
    expect(result.html).not.toContain("hunter2");
    expect(result.html).not.toContain("sk-123");
  });

  it("does not let the click reach the page, and Escape cancels", async () => {
    pageWith(FIXTURE);
    const clicked = vi.fn();
    window.document
      .querySelector("button.primary")
      ?.addEventListener("click", clicked);
    const cancelled = runPickScript();
    window.document.dispatchEvent(
      new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    expect(await cancelled).toBeNull();

    const picked = runPickScript();
    window.document
      .querySelector("button.primary")
      ?.dispatchEvent(
        new window.MouseEvent("click", { bubbles: true, cancelable: true }),
      );
    await picked;
    expect(clicked).not.toHaveBeenCalled();
  });
});

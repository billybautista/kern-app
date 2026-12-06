import { describe, expect, it, vi } from "vitest";
import {
  askCloseChoice,
  hideIfAlive,
  usableDialogParent,
} from "./system-dialog";

function windowDouble(state: { destroyed: boolean; visible: boolean }) {
  return {
    isDestroyed: () => state.destroyed,
    isVisible: () => state.visible,
  };
}

describe("close dialog parent @AC-2", () => {
  it("drops a hidden or destroyed window @AC-2", () => {
    const visible = windowDouble({ destroyed: false, visible: true });
    expect(usableDialogParent(visible)).toBe(visible);
    expect(
      usableDialogParent(windowDouble({ destroyed: false, visible: false })),
    ).toBeNull();
    expect(
      usableDialogParent(windowDouble({ destroyed: true, visible: true })),
    ).toBeNull();
    expect(usableDialogParent(null)).toBeNull();
  });

  it("retries without a parent and still finishes quit if both dialogs fail @AC-2", async () => {
    const hidden = windowDouble({ destroyed: false, visible: false });
    const show = vi.fn(async (parent: typeof hidden | null) => {
      if (parent !== null) {
        throw new Error("sheet on a hidden window");
      }
      return { response: 1 };
    });
    await expect(askCloseChoice(hidden, show)).resolves.toBe("quit");
    expect(show).toHaveBeenCalledTimes(1);
    expect(show).toHaveBeenCalledWith(null);

    const broken = vi.fn(async () => {
      throw new Error("dialog failed");
    });
    await expect(askCloseChoice(hidden, broken)).resolves.toBe("quit");
    expect(broken).toHaveBeenCalledTimes(2);
  });

  it("retries without a parent when the sheet of a visible window fails @AC-2", async () => {
    const visible = windowDouble({ destroyed: false, visible: true });
    const show = vi.fn(async (parent: typeof visible | null) => {
      if (parent !== null) {
        throw new Error("window destroyed while asking");
      }
      return { response: 0 };
    });
    await expect(askCloseChoice(visible, show)).resolves.toBe("background");
    expect(show.mock.calls).toEqual([[visible], [null]]);
  });

  it("goes to the background without touching a destroyed window @AC-2", () => {
    const hide = vi.fn();
    hideIfAlive(null);
    hideIfAlive({ isDestroyed: () => true, hide });
    expect(hide).not.toHaveBeenCalled();
    hideIfAlive({ isDestroyed: () => false, hide });
    expect(hide).toHaveBeenCalledTimes(1);
  });
});

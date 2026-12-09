import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { rightPanelOpenStore } from "./layout-store";
import {
  openDiffPanel,
  resetPanelFocusForTests,
  selectPanelTab,
  usePanelFocus,
} from "./right-panel-focus";

afterEach(() => {
  resetPanelFocusForTests();
  rightPanelOpenStore.reset();
});

describe("openDiffPanel", () => {
  it("opens the right panel on the diff tab, on the file given", () => {
    const { result } = renderHook(() => usePanelFocus());
    act(() => openDiffPanel("src/App.tsx"));
    expect(rightPanelOpenStore.get()).toBe(true);
    expect(result.current).toEqual({ tabId: "diff", diffPath: "src/App.tsx" });
  });

  it("goes back to the diff from another tab and forgets the old file", () => {
    const { result } = renderHook(() => usePanelFocus());
    act(() => openDiffPanel("a.ts"));
    act(() => selectPanelTab("files"));
    expect(result.current.tabId).toBe("files");
    act(() => openDiffPanel());
    expect(result.current).toEqual({ tabId: "diff", diffPath: null });
  });
});

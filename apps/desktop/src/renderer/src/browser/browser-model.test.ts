import { describe, expect, it } from "vitest";
import type { BrowserPick } from "../../../shared/kern-api";
import { describePick, deviceBounds } from "./browser-model";

const AREA = { x: 0, y: 100, width: 600, height: 700 };

describe("deviceBounds", () => {
  it("gives the desktop the whole area", () => {
    expect(deviceBounds(AREA, "desktop")).toEqual(AREA);
  });

  it("centers a phone that fits at its own size", () => {
    const tall = { x: 0, y: 100, width: 600, height: 900 };
    expect(deviceBounds(tall, "phone")).toEqual({
      x: 105,
      y: 100,
      width: 390,
      height: 844,
    });
  });

  it("shrinks a tablet that does not fit, keeping its proportions", () => {
    const bounds = deviceBounds(AREA, "tablet");
    expect(bounds.height).toBeLessThanOrEqual(AREA.height);
    expect(bounds.width).toBeLessThanOrEqual(AREA.width);
    expect(bounds.width / bounds.height).toBeCloseTo(768 / 1024, 1);
  });
});

describe("describePick", () => {
  it("carries the note, selector, html and styles to the agent", () => {
    const pick: BrowserPick = {
      selector: "#save",
      tag: "button",
      text: "Save",
      html: "<button id=save>Save</button>",
      styles: { color: "red", margin: "" },
      rect: { x: 0, y: 0, width: 10, height: 10 },
      pageUrl: "http://localhost:3000/",
      cropPngBase64: null,
    };
    const text = describePick(pick, "Button is too small");
    expect(text).toContain("Button is too small");
    expect(text).toContain("Selector: #save");
    expect(text).toContain("<button id=save>");
    expect(text).toContain("color: red");
    expect(text).not.toContain("margin");
  });
});

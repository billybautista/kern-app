import { describe, expect, it } from "vitest";
import { splitReplyOptions } from "./reply-options";

describe("splitReplyOptions", () => {
  it("takes the options line off the message", () => {
    expect(
      splitReplyOptions(
        "¿Cómo agrupo?\n[[kern:options: Por día | Por semana]]",
      ),
    ).toEqual({ text: "¿Cómo agrupo?", options: ["Por día", "Por semana"] });
  });

  it("leaves a message without options as it is", () => {
    expect(splitReplyOptions("Hola\n[[kern:tasks]]")).toEqual({
      text: "Hola\n[[kern:tasks]]",
      options: [],
    });
  });

  it("ignores an options line that is not the last line", () => {
    const text = "[[kern:options: a | b]]\nmás texto";
    expect(splitReplyOptions(text).options).toEqual([]);
  });

  it("keeps at most four options", () => {
    const { options } = splitReplyOptions("?\n[[kern:options: a|b|c|d|e]]");
    expect(options).toEqual(["a", "b", "c", "d"]);
  });
});

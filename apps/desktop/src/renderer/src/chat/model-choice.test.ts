import { describe, expect, it } from "vitest";
import { makeProvider } from "../testing/fake-kernd";
import { chooseModel, currentChoice } from "./model-choice";

const model = (id: string, efforts: string[]) => ({
  id,
  name: id,
  isDefault: false,
  efforts,
});

describe("chooseModel", () => {
  const choice = { provider: "codex", model: "a", effort: "max" };

  it("keeps the effort when the new model takes it", () => {
    expect(chooseModel(choice, "codex", model("b", ["low", "max"]))).toEqual({
      provider: "codex",
      model: "b",
      effort: "max",
    });
  });

  it("drops an effort the new model does not take", () => {
    expect(chooseModel(choice, "codex", model("b", ["low"])).effort).toBeNull();
  });
});

describe("currentChoice", () => {
  const codex = makeProvider({
    id: "codex",
    name: "Codex",
    models: [{ ...model("new", ["low"]), isDefault: true }, model("old", [])],
  });
  const missing = { ...codex, id: "claude", installed: false };

  it("starts with the default model of the first installed provider", () => {
    expect(currentChoice(null, [missing, codex])).toEqual({
      provider: "codex",
      model: "new",
      effort: null,
    });
    expect(currentChoice(null, [missing])).toBeNull();
  });

  it("keeps the last pick only while it is still offered", () => {
    const picked = { provider: "codex", model: "old", effort: null };
    expect(currentChoice(picked, [codex])).toEqual(picked);
    expect(currentChoice({ ...picked, model: "gone" }, [codex])?.model).toBe(
      "new",
    );
    expect(
      currentChoice({ ...picked, provider: "claude" }, [missing, codex])
        ?.provider,
    ).toBe("codex");
  });
});

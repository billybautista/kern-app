import { describe, expect, it } from "vitest";
import { titleFromText } from "./thread-title";

describe("titleFromText", () => {
  it("drops how the request opens and capitalizes the subject", () => {
    expect(titleFromText("quiero sacar la seccion de documentos")).toBe(
      "Sacar la seccion de documentos",
    );
    expect(titleFromText("Hola, me gustaría agregar un login")).toBe(
      "Agregar un login",
    );
  });

  it("keeps a request that is only the preamble", () => {
    expect(titleFromText("quiero")).toBe("Quiero");
  });

  it("uses the first line with text and trims the end punctuation", () => {
    expect(titleFromText("\n\n que sabes de ditto?\nmás detalle")).toBe(
      "Que sabes de ditto",
    );
  });

  it("cuts at a whole word", () => {
    const title = titleFromText(
      "quisiera un portal cliente para poder mostrar las horas y facturas de cada proyecto",
    );
    expect(title.length).toBeLessThanOrEqual(60);
    expect(title.endsWith(" ")).toBe(false);
    expect(title).toBe(
      "Un portal cliente para poder mostrar las horas y facturas",
    );
  });
});

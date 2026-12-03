import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider, translate, useI18n } from "./index";

afterEach(cleanup);

function SampleView() {
  const { t } = useI18n();
  return (
    <div>
      <h1>{t("onboarding.title")}</h1>
      <p>{t("connection.kerndVersion", { version: "1.2.3" })}</p>
    </div>
  );
}

describe("i18n", () => {
  it("interpolates variables in Spanish catalog strings", () => {
    expect(translate("connection.kerndVersion", { version: "0.4.0" })).toBe(
      "kernd v0.4.0",
    );
    expect(
      translate("shortcuts.conflict", {
        shortcut: "Mod+K",
        command: "Abrir paleta de comandos",
      }),
    ).toBe("El atajo Mod+K ya está asignado a «Abrir paleta de comandos».");
  });

  it("renders Spanish messages through I18nProvider", () => {
    render(
      <I18nProvider>
        <SampleView />
      </I18nProvider>,
    );

    expect(
      screen.getByRole("heading", { name: "Bienvenido a Kern" }),
    ).toBeTruthy();
    expect(screen.getByText("kernd v1.2.3")).toBeTruthy();
  });
});

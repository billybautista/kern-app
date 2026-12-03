import { type RenderResult, render } from "@testing-library/react";
import type { ReactNode } from "react";
import { ToastProvider, TooltipProvider } from "ui";
import { App } from "../App";
import { clearCommandsForTests } from "../commands/command-registry";
import { I18nProvider } from "../i18n";
import { setKerndClientForTests } from "../kernd-connection";
import {
  createFakeKerndClient,
  type FakeKerndClient,
  type FakeKerndOptions,
} from "./fake-kernd";

export function resetRendererTestState(): void {
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
  clearCommandsForTests();
  setKerndClientForTests(null);
  Reflect.deleteProperty(window, "kern");
}

export function renderWithProviders(ui: ReactNode): RenderResult {
  return render(
    <I18nProvider>
      <TooltipProvider delayDuration={0}>
        <ToastProvider>{ui}</ToastProvider>
      </TooltipProvider>
    </I18nProvider>,
  );
}

export function renderShellWithFakeKernd(options: FakeKerndOptions = {}): {
  fake: FakeKerndClient;
  view: RenderResult;
} {
  const fake = createFakeKerndClient(options);
  setKerndClientForTests(fake);
  const view = renderWithProviders(<App />);
  return { fake, view };
}

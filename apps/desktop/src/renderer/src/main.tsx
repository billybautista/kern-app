import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { ToastProvider, TooltipProvider } from "ui";
import { App } from "./App";
import { I18nProvider } from "./i18n";
import { startKerndConnection } from "./kernd-connection";
import { applyThemeToDocument } from "./state/theme-store";
import "./styles.css";

applyThemeToDocument();
startKerndConnection();

const rootElement = document.getElementById("root");
if (rootElement === null) {
  throw new Error("Root element #root was not found");
}

createRoot(rootElement).render(
  <StrictMode>
    <I18nProvider>
      <TooltipProvider>
        <ToastProvider>
          <App />
        </ToastProvider>
      </TooltipProvider>
    </I18nProvider>
  </StrictMode>,
);

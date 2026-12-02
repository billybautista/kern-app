import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { startKerndConnection } from "./kernd-connection";
import "./styles.css";

startKerndConnection();

const rootElement = document.getElementById("root");
if (rootElement === null) {
  throw new Error("Root element #root was not found");
}

createRoot(rootElement).render(
  <StrictMode>
    <App />
  </StrictMode>,
);

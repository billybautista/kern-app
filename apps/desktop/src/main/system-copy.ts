export type SystemLocale = "es" | "en";

export interface SystemCopy {
  taskTitle: string;
  taskBody: (title: string) => string;
  finishedTitle: string;
  finishedBody: (title: string) => string;
  closeMessage: string;
  background: string;
  quit: string;
  cancel: string;
  trayRunning: string;
  trayPending: string;
  trayIdle: string;
}

const SPANISH: SystemCopy = {
  taskTitle: "Kern te necesita",
  taskBody: (title) => `Hay una tarea pendiente en «${title}».`,
  finishedTitle: "Una feature terminó",
  finishedBody: (title) => `«${title}» llegó a un estado final.`,
  closeMessage: "Hay features en curso. ¿Qué querés hacer?",
  background: "Segundo plano",
  quit: "Salir",
  cancel: "Cancelar",
  trayRunning: "En curso",
  trayPending: "Pendientes",
  trayIdle: "Sin features activas",
};

const ENGLISH: SystemCopy = {
  taskTitle: "Kern needs you",
  taskBody: (title) => `There is a pending task in “${title}”.`,
  finishedTitle: "A feature finished",
  finishedBody: (title) => `“${title}” reached a terminal state.`,
  closeMessage: "Features are still running. What should Kern do?",
  background: "Background",
  quit: "Quit",
  cancel: "Cancel",
  trayRunning: "In progress",
  trayPending: "Pending",
  trayIdle: "No active features",
};

export function systemCopy(locale: SystemLocale): SystemCopy {
  return locale === "en" ? ENGLISH : SPANISH;
}

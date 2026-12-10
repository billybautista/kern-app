export type SystemLocale = "es" | "en";

export interface SystemCopy {
  taskTitle: string;
  taskBody: (title: string) => string;
  blockedTitle: string;
  blockedBody: (title: string) => string;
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
  blockedTitle: "Una task se bloqueó",
  blockedBody: (title) => `«${title}» no puede seguir sin vos.`,
  finishedTitle: "Una task terminó",
  finishedBody: (title) => `«${title}» llegó a un estado final.`,
  closeMessage: "Hay tasks en curso. ¿Qué querés hacer?",
  background: "Segundo plano",
  quit: "Salir",
  cancel: "Cancelar",
  trayRunning: "En curso",
  trayPending: "Pendientes",
  trayIdle: "Sin tasks activas",
};

const ENGLISH: SystemCopy = {
  taskTitle: "Kern needs you",
  taskBody: (title) => `There is a pending task in “${title}”.`,
  blockedTitle: "A task is blocked",
  blockedBody: (title) => `“${title}” can't go on without you.`,
  finishedTitle: "A task finished",
  finishedBody: (title) => `“${title}” reached a terminal state.`,
  closeMessage: "Tasks are still running. What should Kern do?",
  background: "Background",
  quit: "Quit",
  cancel: "Cancel",
  trayRunning: "In progress",
  trayPending: "Pending",
  trayIdle: "No active tasks",
};

export function systemCopy(locale: SystemLocale): SystemCopy {
  return locale === "en" ? ENGLISH : SPANISH;
}

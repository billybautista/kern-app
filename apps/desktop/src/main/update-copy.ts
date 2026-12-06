export type UpdateDialogKind = "idle" | "running" | "unknown";

export type UpdateDialogChoice = "confirm" | "postpone";

export type UpdateDialogSpec = {
  type: "info" | "warning";
  title: string;
  message: string;
  detail: string;
  confirmLabel: string;
  postponeLabel: string;
};

export const updateMenuCopy = {
  check: "Buscar actualizaciones…",
  install: "Instalar actualización…",
} as const;

export function updateDialogSpec(
  kind: UpdateDialogKind,
  version: string,
): UpdateDialogSpec {
  const postponeLabel = "Más tarde";
  if (kind === "running") {
    return {
      type: "warning",
      title: "Hay trabajo en curso",
      message: `Hay al menos una feature en ejecución. Reiniciar para instalar ${version} puede interrumpir ese trabajo.`,
      detail:
        "Si elegís más tarde, kernd sigue andando y la actualización queda pendiente. Salir de Kern no la instala.",
      confirmLabel: "Reiniciar de todos modos",
      postponeLabel,
    };
  }
  if (kind === "unknown") {
    return {
      type: "warning",
      title: "No se pudo confirmar el estado",
      message:
        "Kern no pudo confirmar si hay features en ejecución, así que no va a reiniciar.",
      detail: "La actualización sigue pendiente. Podés reintentar la consulta.",
      confirmLabel: "Reintentar",
      postponeLabel,
    };
  }
  return {
    type: "info",
    title: "Actualización lista",
    message: `La versión ${version} ya está descargada. Kern se cierra y vuelve a abrir para instalarla.`,
    detail:
      "Si elegís más tarde, la actualización queda pendiente. Salir de Kern no la instala.",
    confirmLabel: "Reiniciar e instalar",
    postponeLabel,
  };
}

export function choiceFromDialogResponse(response: number): UpdateDialogChoice {
  return response === 0 ? "confirm" : "postpone";
}

export interface FolderPicker {
  readonly kind: "native" | "simulated";
  pick(): Promise<string | null>;
}

export function createFolderPicker(
  openSimulatedPicker: () => Promise<string | null>,
): FolderPicker {
  const nativeDialog =
    typeof window !== "undefined" ? window.kern?.dialog : undefined;

  if (nativeDialog !== undefined) {
    return {
      kind: "native",
      pick: () => nativeDialog.pickFolder(),
    };
  }

  return {
    kind: "simulated",
    pick: openSimulatedPicker,
  };
}

export function folderName(path: string): string {
  return (
    path
      .split(/[/\\]+/)
      .filter(Boolean)
      .at(-1) ?? ""
  );
}

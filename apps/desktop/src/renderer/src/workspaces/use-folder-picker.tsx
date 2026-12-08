import { type ReactNode, useRef, useState } from "react";
import { createFolderPicker } from "./folder-picker";
import { SimulatedFolderPickerDialog } from "./SimulatedFolderPickerDialog";

/**
 * Asks for a folder: with the system dialog in the app, or by typing the path
 * on the web. `dialog` must be rendered outside any form, because its own
 * submit would reach that form too.
 */
export function useFolderPicker(): {
  pickFolder: () => Promise<string | null>;
  dialog: ReactNode;
} {
  const [open, setOpen] = useState(false);
  const resolveRef = useRef<((path: string | null) => void) | null>(null);

  return {
    pickFolder: () =>
      createFolderPicker(
        () =>
          new Promise<string | null>((resolve) => {
            resolveRef.current = resolve;
            setOpen(true);
          }),
      ).pick(),
    dialog: (
      <SimulatedFolderPickerDialog
        open={open}
        onResolve={(path) => {
          setOpen(false);
          const resolve = resolveRef.current;
          resolveRef.current = null;
          resolve?.(path);
        }}
      />
    ),
  };
}

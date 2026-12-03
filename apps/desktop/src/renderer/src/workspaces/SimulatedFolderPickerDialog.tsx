import { type FormEvent, useEffect, useState } from "react";
import { Button, Dialog, Input } from "ui";
import { useI18n } from "../i18n";

export interface SimulatedFolderPickerDialogProps {
  open: boolean;
  onResolve: (path: string | null) => void;
}

export function SimulatedFolderPickerDialog({
  open,
  onResolve,
}: SimulatedFolderPickerDialogProps) {
  const { t } = useI18n();
  const [pathValue, setPathValue] = useState("");

  useEffect(() => {
    if (open) {
      setPathValue("");
    }
  }, [open]);

  function handleSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    const trimmed = pathValue.trim();
    if (trimmed.length === 0) {
      return;
    }
    onResolve(trimmed);
  }

  return (
    <Dialog.Root
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen) {
          onResolve(null);
        }
      }}
    >
      <Dialog.Content className="max-w-md">
        <Dialog.Title>{t("folderPicker.title")}</Dialog.Title>
        <Dialog.Description>{t("folderPicker.description")}</Dialog.Description>

        <form
          onSubmit={handleSubmit}
          className="mt-[var(--kern-space-4)] flex flex-col gap-[var(--kern-space-4)]"
        >
          <div className="flex flex-col gap-[var(--kern-space-1)]">
            <label
              htmlFor="simulated-folder-path"
              className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]"
            >
              {t("folderPicker.pathLabel")}
            </label>
            <Input
              id="simulated-folder-path"
              value={pathValue}
              placeholder={t("folderPicker.pathPlaceholder")}
              onChange={(event) => setPathValue(event.target.value)}
            />
          </div>

          <div className="flex justify-end gap-[var(--kern-space-2)]">
            <Button
              type="button"
              variant="ghost"
              onClick={() => onResolve(null)}
            >
              {t("folderPicker.cancel")}
            </Button>
            <Button
              type="submit"
              variant="primary"
              disabled={pathValue.trim().length === 0}
            >
              {t("folderPicker.confirm")}
            </Button>
          </div>
        </form>
      </Dialog.Content>
    </Dialog.Root>
  );
}

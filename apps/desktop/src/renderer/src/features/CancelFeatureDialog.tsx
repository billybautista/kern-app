import { useState } from "react";
import { Button, Dialog, Textarea } from "ui";
import { useI18n } from "../i18n";
import type { FeatureActions } from "./use-feature-actions";

export interface CancelFeatureDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  actions: FeatureActions;
}

/** Asks before cancelling the task, with an optional reason. */
export function CancelFeatureDialog({
  open,
  onOpenChange,
  actions,
}: CancelFeatureDialogProps) {
  const { t } = useI18n();
  const [reason, setReason] = useState("");
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Content data-testid="feature-cancel-dialog">
        <Dialog.Title>{t("feature.cancel.title")}</Dialog.Title>
        <Dialog.Description>
          {t("feature.cancel.description")}
        </Dialog.Description>
        <div className="mt-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-3)]">
          <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
            <label htmlFor="feature-cancel-reason">
              {t("feature.cancel.reason")}
            </label>
            <Textarea
              id="feature-cancel-reason"
              value={reason}
              onChange={(event) => setReason(event.target.value)}
            />
          </div>
          <div className="flex justify-end gap-[var(--kern-space-2)]">
            <Dialog.Close asChild>
              <Button size="sm" variant="ghost">
                {t("feature.cancel.keep")}
              </Button>
            </Dialog.Close>
            <Button
              size="sm"
              variant="danger"
              data-testid="feature-cancel-confirm"
              disabled={actions.busy !== null}
              onClick={() => {
                void actions.cancel(reason).then((ok) => {
                  if (ok) {
                    onOpenChange(false);
                    setReason("");
                  }
                });
              }}
            >
              {t("feature.cancel.confirm")}
            </Button>
          </div>
        </div>
      </Dialog.Content>
    </Dialog.Root>
  );
}

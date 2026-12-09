import type { FeatureDetail } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";

/**
 * A task whose brief is approved but that has not started yet starts here,
 * with the workflow of the project. The workflow is how the project works:
 * it is edited in the project settings, not per task.
 */
export function FeatureStartPanel({
  featureId,
  onFeature,
}: {
  featureId: string;
  onFeature: (detail: FeatureDetail) => void;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);

  async function start(): Promise<void> {
    setBusy(true);
    setErrorKey(null);
    try {
      onFeature(await getKerndClient().request("feature.start", { featureId }));
    } catch (error) {
      setErrorKey(mapKerndErrorToI18nKey(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section
      data-testid="feature-start-panel"
      className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-4)]"
    >
      <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("feature.start.hint")}
      </p>
      {errorKey !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(errorKey)}
        </p>
      ) : null}
      <div>
        <Button
          variant="primary"
          data-testid="feature-start"
          disabled={busy}
          onClick={() => void start()}
        >
          {t("feature.start.run")}
        </Button>
      </div>
    </section>
  );
}

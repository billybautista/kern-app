import type {
  FeatureDetail,
  FeatureSizeInfo,
  ScopeRiskInfo,
  ScopeSizeInfo,
} from "protocol-ts";
import { useState } from "react";
import { Button, Select } from "ui";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";

const SIZES: readonly ScopeSizeInfo[] = ["small", "normal", "large"];

const SIZE_KEYS: Record<ScopeSizeInfo, I18nKey> = {
  small: "size.small",
  normal: "size.normal",
  large: "size.large",
};

const ROUTE_KEYS: Record<ScopeSizeInfo, I18nKey> = {
  small: "size.route.small",
  normal: "size.route.normal",
  large: "size.route.large",
};

const RISK_KEYS: Record<ScopeRiskInfo, I18nKey> = {
  product_decision: "size.risk.product_decision",
  schema_change: "size.risk.schema_change",
  cross_repo_contract: "size.risk.cross_repo_contract",
  permissions: "size.risk.permissions",
  payments: "size.risk.payments",
  new_configuration: "size.risk.new_configuration",
  services_required: "size.risk.services_required",
  manual_criteria: "size.risk.manual_criteria",
};

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

/** The size of a task that has not started, and what starting it will do. */
export function TaskSizePanel({
  featureId,
  size,
  briefVersion,
  blocked,
  onFeature,
  onSplit,
}: {
  featureId: string;
  size: FeatureSizeInfo;
  briefVersion: number;
  /** A question or an adjustment is pending: nothing can start yet. */
  blocked: boolean;
  onFeature: (detail: FeatureDetail) => void;
  /** Absent when the session has no conversation to propose the tasks in. */
  onSplit?: (() => Promise<void>) | undefined;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);
  const chosen = size.chosen ?? size.suggested ?? "normal";

  async function run(action: () => Promise<void>): Promise<void> {
    setBusy(true);
    setErrorKey(null);
    try {
      await action();
    } catch (error) {
      setErrorKey(mapKerndErrorToI18nKey(error));
    } finally {
      setBusy(false);
    }
  }

  const client = getKerndClient();
  return (
    <section
      data-testid="task-size"
      data-effective-size={size.effective}
      aria-label={t("size.label")}
      className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
    >
      <div className="flex flex-wrap items-center gap-[var(--kern-space-3)]">
        <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
          {t("size.label")}
        </h3>
        <Select
          aria-label={t("size.label")}
          value={chosen}
          disabled={busy}
          options={SIZES.map((value) => ({
            value,
            label: t(SIZE_KEYS[value]),
          }))}
          onValueChange={(value) =>
            void run(async () => {
              onFeature(
                await client.request("feature.set_size", {
                  featureId,
                  briefVersion,
                  size: value as ScopeSizeInfo,
                }),
              );
            })
          }
        />
      </div>
      {size.suggested != null ? (
        <p data-testid="task-size-reason" className={MUTED}>
          {t("size.suggested", { size: t(SIZE_KEYS[size.suggested]) })}
          {size.reason == null ? "" : ` ${size.reason}`}
        </p>
      ) : null}
      {size.promotionReasons.length > 0 ? (
        <p
          role="status"
          data-testid="task-size-promotion"
          className="text-[length:var(--kern-font-size-sm)]"
        >
          {t("size.promoted", {
            reasons: size.promotionReasons
              .map((reason) => t(RISK_KEYS[reason]))
              .join(", "),
          })}
        </p>
      ) : null}
      <p className={MUTED}>{t(ROUTE_KEYS[size.effective])}</p>
      {errorKey !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(errorKey)}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        <Button
          variant="primary"
          data-testid="task-start"
          disabled={busy || blocked}
          onClick={() =>
            void run(async () => {
              onFeature(await client.request("feature.start", { featureId }));
            })
          }
        >
          {t("size.start")}
        </Button>
        {size.effective === "large" && onSplit !== undefined ? (
          <Button
            variant="secondary"
            data-testid="task-split"
            disabled={busy || blocked}
            onClick={() => void run(onSplit)}
          >
            {t("size.split")}
          </Button>
        ) : null}
      </div>
    </section>
  );
}

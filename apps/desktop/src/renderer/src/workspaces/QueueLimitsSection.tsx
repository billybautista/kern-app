import type {
  QueueLimitsResult,
  QueueLimitsSetParams,
  QueueLimitValues,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Button, Select } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";

type LimitField = keyof QueueLimitValues;

function rangeOptions(max: number): { value: string; label: string }[] {
  return Array.from({ length: max }, (_, index) => ({
    value: String(index + 1),
    label: String(index + 1),
  }));
}

/** Applies to the whole kernd, not to one workspace, and takes effect without a restart. */
export function QueueLimitsSection() {
  const { t } = useI18n();
  const [limits, setLimits] = useState<QueueLimitsResult | null>(null);
  const [failed, setFailed] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let stop = false;
    getKerndClient()
      .request("settings.queue_limits.get", {})
      .then((result) => {
        if (!stop) {
          setLimits(result);
        }
      })
      .catch(() => {
        if (!stop) {
          setFailed(true);
        }
      });
    return () => {
      stop = true;
    };
  }, []);

  async function save(params: QueueLimitsSetParams): Promise<void> {
    setSaving(true);
    setFailed(false);
    try {
      setLimits(
        await getKerndClient().request("settings.queue_limits.set", params),
      );
    } catch {
      setFailed(true);
    } finally {
      setSaving(false);
    }
  }

  const fields: { field: LimitField; label: string }[] = [
    { field: "agents", label: t("settings.queue.agents") },
    { field: "heavy", label: t("settings.queue.heavy") },
  ];

  return (
    <section
      data-testid="queue-limits"
      aria-labelledby="queue-limits-title"
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <h3
        id="queue-limits-title"
        className="text-[length:var(--kern-font-size-md)] font-semibold"
      >
        {t("settings.queue.title")}
      </h3>
      <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("settings.queue.hint")} {t("settings.queue.scope")}
      </p>
      {failed ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t("settings.queue.error")}
        </p>
      ) : null}
      {limits === null ? (
        failed ? null : (
          <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("settings.queue.loading")}
          </p>
        )
      ) : (
        <>
          <div className="flex flex-wrap gap-[var(--kern-space-4)]">
            {fields.map(({ field, label }) => (
              <div
                key={field}
                className="flex flex-col gap-[var(--kern-space-1)]"
              >
                <span
                  aria-hidden
                  className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]"
                >
                  {label}
                </span>
                <Select
                  aria-label={label}
                  value={String(limits.current[field])}
                  options={rangeOptions(limits.max[field])}
                  disabled={saving}
                  onValueChange={(value) =>
                    void save({ [field]: Number(value) })
                  }
                />
              </div>
            ))}
          </div>
          <div className="flex flex-wrap items-center gap-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)]">
            <span data-testid="queue-limits-recommended">
              {t("settings.queue.recommended", {
                agents: limits.recommended.agents,
                heavy: limits.recommended.heavy,
              })}
            </span>
            {limits.customized ? (
              <Button
                size="sm"
                variant="secondary"
                data-testid="queue-limits-reset"
                disabled={saving}
                onClick={() => void save({ reset: true })}
              >
                {t("settings.queue.reset")}
              </Button>
            ) : (
              <span className="text-[var(--kern-color-text-muted)]">
                {t("settings.queue.following")}
              </span>
            )}
          </div>
        </>
      )}
    </section>
  );
}

import type {
  QueueLimitsResult,
  QueueLimitsSetParams,
  QueueLimitValues,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Button, Select } from "ui";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import {
  SettingsError,
  SettingsGroup,
  SettingsHint,
  SettingsRow,
} from "./SettingsPrimitives";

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
    <div
      data-testid="queue-limits"
      className="flex flex-col gap-[var(--kern-space-4)]"
    >
      {failed ? (
        <SettingsError>{t("settings.queue.error")}</SettingsError>
      ) : null}
      <SettingsGroup
        title={t("settings.queue.title")}
        description={`${t("settings.queue.hint")} ${t("settings.queue.scope")}`}
      >
        {limits === null ? (
          failed ? null : (
            <SettingsHint>{t("settings.queue.loading")}</SettingsHint>
          )
        ) : (
          <>
            {fields.map(({ field, label }) => (
              <SettingsRow key={field} title={label}>
                <Select
                  aria-label={label}
                  className="min-w-20"
                  value={String(limits.current[field])}
                  options={rangeOptions(limits.max[field])}
                  disabled={saving}
                  onValueChange={(value) =>
                    void save({ [field]: Number(value) })
                  }
                />
              </SettingsRow>
            ))}
            <SettingsRow
              title={t("settings.queue.recommendedTitle")}
              description={
                <span data-testid="queue-limits-recommended">
                  {t("settings.queue.recommended", {
                    agents: limits.recommended.agents,
                    heavy: limits.recommended.heavy,
                  })}
                </span>
              }
            >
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
                <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                  {t("settings.queue.following")}
                </span>
              )}
            </SettingsRow>
          </>
        )}
      </SettingsGroup>
    </div>
  );
}

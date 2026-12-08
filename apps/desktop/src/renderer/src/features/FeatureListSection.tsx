import type { FeatureStatus, FeatureSummary, HumanTaskItem } from "protocol-ts";
import { useState } from "react";
import { Badge, Button } from "ui";
import { useI18n } from "../i18n";
import { useFeatures } from "../kernd-data";
import { featureStatusKey, featureStatusTone } from "./feature-status";
import { featureWaitsForUser } from "./follow-model";

export interface FeatureListSectionProps {
  workspaceId: string;
  inboxTasks: readonly HumanTaskItem[];
  onOpenFeature: (featureId: string) => void;
}

function byRecent(left: FeatureSummary, right: FeatureSummary): number {
  return right.updatedAt.localeCompare(left.updatedAt);
}

export function FeatureListSection({
  workspaceId,
  inboxTasks,
  onOpenFeature,
}: FeatureListSectionProps) {
  const { t } = useI18n();
  const { features, loading, error } = useFeatures(workspaceId);
  const [filter, setFilter] = useState<FeatureStatus | "all">("all");

  const present = [...new Set(features.map((feature) => feature.status))];
  const activeFilter =
    filter !== "all" && !present.includes(filter) ? "all" : filter;
  const visible = features
    .filter(
      (feature) => activeFilter === "all" || feature.status === activeFilter,
    )
    .sort(byRecent);

  return (
    <section
      data-testid="feature-list"
      aria-labelledby="feature-list-heading"
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <h3
        id="feature-list-heading"
        className="text-[length:var(--kern-font-size-md)] font-medium"
      >
        {t("features.list.heading")}
      </h3>
      {features.length > 0 ? (
        <fieldset className="flex flex-wrap gap-[var(--kern-space-1)] border-0 p-0">
          <legend className="sr-only">{t("features.filter.label")}</legend>
          <Button
            size="sm"
            variant={activeFilter === "all" ? "secondary" : "ghost"}
            aria-pressed={activeFilter === "all"}
            data-testid="feature-filter"
            data-filter="all"
            onClick={() => setFilter("all")}
          >
            {t("features.filter.all")}
          </Button>
          {present.map((status) => (
            <Button
              key={status}
              size="sm"
              variant={activeFilter === status ? "secondary" : "ghost"}
              aria-pressed={activeFilter === status}
              data-testid="feature-filter"
              data-filter={status}
              onClick={() => setFilter(status)}
            >
              {t(featureStatusKey(status))}
            </Button>
          ))}
        </fieldset>
      ) : null}
      {error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(error)}
        </p>
      ) : null}
      {loading && features.length === 0 ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("features.list.loading")}
        </p>
      ) : null}
      {!loading && features.length === 0 && error === null ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("features.list.empty")}
        </p>
      ) : null}
      <ul className="flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)] empty:hidden">
        {visible.map((feature) => (
          <li key={feature.id}>
            <button
              type="button"
              data-testid="feature-row"
              data-feature-id={feature.id}
              data-feature-status={feature.status}
              aria-label={t("features.row.open", { title: feature.title })}
              onClick={() => onOpenFeature(feature.id)}
              className="kern-focus-ring flex w-full cursor-pointer items-center gap-[var(--kern-space-4)] px-[var(--kern-space-2)] py-[var(--kern-space-3)] text-left transition-colors hover:bg-[var(--kern-color-surface)]"
            >
              <span className="w-10 shrink-0 text-[length:var(--kern-font-size-sm)] tabular-nums text-[var(--kern-color-text-muted)]">
                {feature.readableId}
              </span>
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate">{feature.title}</span>
                <span className="truncate text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
                  {feature.currentStep != null
                    ? t("features.row.step", { step: feature.currentStep })
                    : t("features.row.noStep")}
                </span>
              </span>
              {featureWaitsForUser(feature.id, inboxTasks) ? (
                <Badge tone="warning" data-testid="feature-row-waits">
                  {t("feature.waitsForYou")}
                </Badge>
              ) : null}
              <Badge tone={featureStatusTone(feature.status)}>
                {t(featureStatusKey(feature.status))}
              </Badge>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

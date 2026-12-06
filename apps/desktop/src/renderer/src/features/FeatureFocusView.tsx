import type { FeatureDetail } from "protocol-ts";
import { useEffect, useState } from "react";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";

export function FeatureFocusView({ featureId }: { featureId: string }) {
  const { t } = useI18n();
  const [feature, setFeature] = useState<FeatureDetail | null>(null);
  const [missing, setMissing] = useState(false);

  useEffect(() => {
    let stop = false;
    setMissing(false);
    setFeature(null);
    void getKerndClient()
      .request("feature.get", { featureId })
      .then((detail) => {
        if (!stop) {
          setFeature(detail);
        }
      })
      .catch(() => {
        if (!stop) {
          setMissing(true);
        }
      });
    return () => {
      stop = true;
    };
  }, [featureId]);

  if (missing) {
    return (
      <p className="p-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)]">
        {t("feature.focus.missing")}
      </p>
    );
  }
  if (feature === null) {
    return (
      <p className="p-[var(--kern-space-6)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("feature.focus.loading")}
      </p>
    );
  }
  return (
    <article className="flex flex-col gap-[var(--kern-space-2)] p-[var(--kern-space-6)]">
      <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
        {feature.readableId}
      </p>
      <h2 className="text-[length:var(--kern-font-size-xl)] font-semibold">
        {feature.title}
      </h2>
    </article>
  );
}

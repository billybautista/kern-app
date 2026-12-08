import type { FeatureStatus } from "protocol-ts";
import type { BadgeTone } from "ui";
import type { I18nKey } from "../i18n";

export function featureStatusKey(status: FeatureStatus): I18nKey {
  switch (status) {
    case "running":
      return "feature.status.running";
    case "waiting_for_user":
      return "feature.status.waiting";
    case "paused":
      return "feature.status.paused";
    case "blocked":
      return "feature.status.blocked";
    case "interrupted":
      return "feature.status.interrupted";
    case "completed":
      return "feature.status.completed";
    case "failed":
      return "feature.status.failed";
    case "cancelled":
      return "feature.status.cancelled";
  }
}

export function featureStatusTone(status: FeatureStatus): BadgeTone {
  switch (status) {
    case "running":
      return "info";
    case "waiting_for_user":
    case "paused":
    case "interrupted":
      return "warning";
    case "blocked":
    case "failed":
      return "danger";
    case "completed":
      return "success";
    case "cancelled":
      return "neutral";
  }
}

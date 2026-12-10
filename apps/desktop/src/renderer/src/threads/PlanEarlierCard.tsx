import { ChevronRight, ListChecks } from "lucide-react";
import type { Backlog } from "protocol-ts";
import { useI18n } from "../i18n";
import { openSessionPanel } from "../state/layout-store";
import { partOf } from "./plan-anchors";

/**
 * A plan the conversation already moved past, left in its place as one quiet
 * line: the plan that holds now shows further down, after what changed it.
 */
export function PlanEarlierCard({ backlog }: { backlog: Backlog }) {
  const { t } = useI18n();
  const gist =
    backlog.summary ??
    backlog.understanding?.goal ??
    backlog.items.map((item) => item.title).join(" · ");
  return (
    <button
      type="button"
      data-testid="plan-earlier"
      data-version={backlog.version}
      onClick={() =>
        openSessionPanel(partOf(backlog) === "technical" ? "technical" : "plan")
      }
      className="kern-focus-ring group my-[var(--kern-space-2)] flex w-full cursor-pointer items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)] transition-colors hover:bg-[var(--kern-color-surface)]"
    >
      <ListChecks
        aria-hidden
        size={16}
        strokeWidth={1.75}
        className="shrink-0"
      />
      <span className="shrink-0 font-semibold">{t("plan.earlier.title")}</span>
      <span className="min-w-0 flex-1 truncate">{gist}</span>
      <ChevronRight
        aria-hidden
        size={16}
        strokeWidth={1.75}
        className="shrink-0 transition-transform group-hover:translate-x-0.5"
      />
    </button>
  );
}

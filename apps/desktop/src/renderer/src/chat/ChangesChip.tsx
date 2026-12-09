import { GitBranch } from "lucide-react";
import type { ChatChangesResult } from "protocol-ts";
import { useI18n } from "../i18n";
import { openDiffPanel } from "../state/right-panel-focus";
import { LineCounts } from "./TurnWork";

/** The branch the chat works on and how much it differs from the last commit. */
export function ChangesChip({ changes }: { changes: ChatChangesResult }) {
  const { t } = useI18n();
  if (changes.files.length === 0) {
    return null;
  }
  return (
    <button
      type="button"
      data-testid="chat-changes"
      title={t("chat.changes.title")}
      aria-label={t("chat.changes.open")}
      onClick={() => openDiffPanel()}
      className="kern-focus-ring flex cursor-pointer items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
    >
      <GitBranch aria-hidden size={14} strokeWidth={1.75} />
      {changes.branch !== undefined && changes.branch !== null ? (
        <span>{changes.branch}</span>
      ) : null}
      <LineCounts additions={changes.additions} deletions={changes.deletions} />
    </button>
  );
}

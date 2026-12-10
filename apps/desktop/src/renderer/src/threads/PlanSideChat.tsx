import { Check, LoaderCircle } from "lucide-react";
import type { ChatMessage } from "protocol-ts";
import { type ReactNode, useEffect, useRef } from "react";
import { MarkdownMessage } from "../chat/MarkdownMessage";
import { useI18n } from "../i18n";
import { PlanChangeComposer } from "./PlanChangeComposer";

/** What became of the last thing asked, so the user never wonders if it was done. */
export type PlanSideChatStatus =
  | { kind: "working" }
  | { kind: "updating" }
  | { kind: "updated"; version: number }
  | { kind: "unchanged" };

function StatusLine({ status }: { status: PlanSideChatStatus }) {
  const { t } = useI18n();
  if (status.kind === "working" || status.kind === "updating") {
    return (
      <p
        data-testid="plan-side-chat-working"
        role="status"
        className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
      >
        <LoaderCircle aria-hidden size={14} className="animate-spin" />
        {t(
          status.kind === "working"
            ? "plan.sideChat.working"
            : "plan.sideChat.updating",
        )}
      </p>
    );
  }
  if (status.kind === "updated") {
    return (
      <p
        data-testid="plan-side-chat-updated"
        role="status"
        className="flex items-start gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] bg-[color-mix(in_srgb,var(--kern-color-accent)_12%,transparent)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-accent-text)]"
      >
        <Check
          aria-hidden
          size={14}
          strokeWidth={2.5}
          className="mt-[0.2em] shrink-0"
        />
        {t("plan.sideChat.updated", { n: status.version })}
      </p>
    );
  }
  return (
    <p
      data-testid="plan-side-chat-unchanged"
      className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
    >
      {t("plan.sideChat.unchanged")}
    </p>
  );
}

/**
 * A chat of the plan's own beside the full plan: it starts empty and keeps
 * only what was asked about this plan and the replies, while the plan at its
 * left changes. The rest of the session's conversation stays in the chat.
 */
export function PlanSideChat({
  messages,
  disabled,
  running,
  onSend,
  actions,
  status,
}: {
  status: PlanSideChatStatus | null;
  /** What to do with the plan as it is, kept beside the box to change it. */
  actions?: ReactNode;
  messages: readonly ChatMessage[];
  disabled: boolean;
  running: boolean;
  onSend: (message: string) => Promise<void>;
}) {
  const { t } = useI18n();
  const endRef = useRef<HTMLDivElement>(null);
  const tail = messages.at(-1);
  const tailKey = `${tail?.id ?? ""}:${tail?.text.length ?? 0}:${status?.kind ?? ""}`;
  // biome-ignore lint/correctness/useExhaustiveDependencies: follows each new message and each reply as it grows
  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
  }, [tailKey]);

  return (
    <aside
      data-testid="plan-side-chat"
      aria-label={t("plan.sideChat.title")}
      className="flex w-[26rem] max-w-[40%] shrink-0 flex-col border-l border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
    >
      <h2 className="shrink-0 px-[var(--kern-space-5)] pt-[var(--kern-space-4)] pb-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-semibold text-[var(--kern-color-text-muted)]">
        {t("plan.sideChat.title")}
      </h2>
      <div className="min-h-0 flex-1 overflow-y-auto px-[var(--kern-space-5)] py-[var(--kern-space-2)] [overflow-wrap:anywhere]">
        {messages.length === 0 ? (
          <p
            data-testid="plan-side-chat-empty"
            className="text-[length:var(--kern-font-size-sm)] leading-relaxed text-[var(--kern-color-text-muted)]"
          >
            {t("plan.sideChat.empty")}
          </p>
        ) : (
          <ol className="flex flex-col gap-[var(--kern-space-4)] text-[length:var(--kern-font-size-md)]">
            {messages.map((message) =>
              message.role === "user" ? (
                <li
                  key={message.id}
                  data-testid="plan-chat-request"
                  className="max-w-[85%] self-end whitespace-pre-wrap rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] px-[var(--kern-space-3)] py-[var(--kern-space-2)]"
                >
                  {message.text}
                </li>
              ) : (
                <li
                  key={message.id}
                  data-testid="plan-chat-reply"
                  className="leading-relaxed text-[var(--kern-color-text)]"
                >
                  <MarkdownMessage text={message.text} />
                </li>
              ),
            )}
          </ol>
        )}
        {status !== null ? (
          <div className="mt-[var(--kern-space-4)]">
            <StatusLine status={status} />
          </div>
        ) : null}
        <div ref={endRef} />
      </div>
      <PlanChangeComposer
        fixed
        actions={actions}
        disabled={disabled || running}
        running={false}
        onSend={onSend}
      />
    </aside>
  );
}

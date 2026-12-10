import { ArrowUp } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useI18n } from "../i18n";

/**
 * A chat box at the foot of the plan: what the user writes goes to the
 * orchestrator as a change to this plan, without leaving it to find the chat.
 * Enter sends; Shift+Enter breaks the line.
 */
export function PlanChangeComposer({
  disabled,
  running,
  onSend,
  actions,
  fixed = false,
}: {
  /** Below the scrolling plan instead of stuck to its scroll: the box never moves. */
  fixed?: boolean;
  /** Buttons kept with the box, so the pinned footer never hides them. */
  actions?: ReactNode;
  disabled: boolean;
  running: boolean;
  onSend: (message: string) => Promise<void>;
}) {
  const { t } = useI18n();
  const [text, setText] = useState("");
  const message = text.trim();
  const blocked = disabled || running;
  const send = async () => {
    if (blocked || message === "") {
      return;
    }
    setText("");
    await onSend(message);
  };
  return (
    <>
      {/* Empty, but the parent's gap around it keeps the plan clear of the footer at the end of the scroll. */}
      {fixed ? null : <div aria-hidden className="h-0" />}
      <div
        className={
          fixed
            ? "relative mx-auto flex w-full max-w-3xl shrink-0 flex-col gap-[var(--kern-space-2)] px-[var(--kern-space-4)] pt-[var(--kern-space-3)] pb-[var(--kern-space-4)]"
            : "sticky bottom-0 mt-auto -mb-[var(--kern-space-4)] flex flex-col gap-[var(--kern-space-2)] pt-[var(--kern-space-3)] pb-[var(--kern-space-4)]"
        }
      >
        {/* No box of its own: what scrolls behind is only darkened, more the closer it gets. */}
        <div
          aria-hidden
          className={
            fixed
              ? "pointer-events-none absolute inset-x-0 bottom-full h-10 bg-[linear-gradient(to_bottom,transparent,color-mix(in_srgb,var(--kern-color-bg)_92%,transparent))]"
              : "pointer-events-none absolute inset-x-0 -top-12 -bottom-12 -z-10 bg-[linear-gradient(to_bottom,transparent,color-mix(in_srgb,var(--kern-color-bg)_97%,transparent)_3rem)]"
          }
        />
        {actions}
        <div className="flex items-end gap-[var(--kern-space-2)] rounded-[var(--kern-radius-xl)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-surface)] py-[var(--kern-space-2)] pr-[var(--kern-space-2)] pl-[var(--kern-space-4)] shadow-[var(--kern-shadow-md)] transition-colors focus-within:border-[var(--kern-color-accent)]">
          <textarea
            data-testid="plan-change-input"
            rows={1}
            value={text}
            disabled={disabled}
            aria-label={t("plan.chat.label")}
            placeholder={t("plan.chat.placeholder")}
            onChange={(event) => setText(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey) {
                event.preventDefault();
                void send();
              }
            }}
            className="field-sizing-content max-h-40 min-h-7 flex-1 resize-none bg-transparent py-[var(--kern-space-1)] font-[family-name:var(--kern-font-sans)] text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text)] outline-none placeholder:text-[var(--kern-color-text-muted)]"
          />
          <button
            type="button"
            data-testid="backlog-change-send"
            aria-label={t("backlog.change.send")}
            disabled={blocked || message === ""}
            onClick={() => void send()}
            className="kern-focus-ring flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent)] text-[var(--kern-color-accent-fg)] transition-colors hover:bg-[var(--kern-color-accent-hover)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            <ArrowUp aria-hidden size={16} strokeWidth={2.25} />
          </button>
        </div>
        {running ? (
          <p
            data-testid="backlog-running"
            className="px-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
          >
            {t("backlog.running")}
          </p>
        ) : null}
      </div>
    </>
  );
}

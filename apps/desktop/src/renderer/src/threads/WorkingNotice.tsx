import { LoaderCircle } from "lucide-react";
import type { ReactNode } from "react";

/** A line that says the agent is busy: a spinner next to what it is doing. */
export function WorkingNotice({
  children,
  className = "",
  "data-testid": testId,
}: {
  children: ReactNode;
  className?: string;
  "data-testid"?: string | undefined;
}) {
  return (
    <p
      role="status"
      aria-live="polite"
      data-testid={testId}
      className={`flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)] ${className}`}
    >
      <LoaderCircle
        aria-hidden
        size={14}
        strokeWidth={2}
        className="shrink-0 animate-spin text-[var(--kern-color-info)] motion-reduce:animate-none"
      />
      <span className="kern-working-text">{children}</span>
    </p>
  );
}

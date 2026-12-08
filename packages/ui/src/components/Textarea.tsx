import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export interface TextareaProps extends ComponentProps<"textarea"> {}

export function Textarea({ className, ...rest }: TextareaProps) {
  return (
    <textarea
      className={joinClasses(
        "kern-focus-ring min-h-[84px] w-full rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg)] p-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text)] placeholder:text-[var(--kern-color-text-muted)] transition-colors hover:border-[var(--kern-color-text-muted)] aria-[invalid=true]:border-[var(--kern-color-danger)] disabled:cursor-not-allowed disabled:opacity-50",
        className,
      )}
      {...rest}
    />
  );
}

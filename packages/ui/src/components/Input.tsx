import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export interface InputProps extends ComponentProps<"input"> {}

export function Input({ className, ...rest }: InputProps) {
  return (
    <input
      className={joinClasses(
        "kern-focus-ring h-8 w-full rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg)] px-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text)] placeholder:text-[var(--kern-color-text-muted)] transition-colors hover:border-[var(--kern-color-text-muted)] aria-[invalid=true]:border-[var(--kern-color-danger)] disabled:cursor-not-allowed disabled:opacity-50",
        className,
      )}
      {...rest}
    />
  );
}

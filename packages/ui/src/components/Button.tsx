import type { ComponentProps, KeyboardEvent } from "react";
import { joinClasses } from "../class-names";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger";
export type ButtonSize = "sm" | "md";

export interface ButtonProps extends ComponentProps<"button"> {
  variant?: ButtonVariant | undefined;
  size?: ButtonSize | undefined;
}

const VARIANT_CLASSES: Record<ButtonVariant, string> = {
  primary:
    "bg-[var(--kern-color-accent)] text-[var(--kern-color-accent-fg)] border-transparent hover:bg-[var(--kern-color-accent-hover)]",
  secondary:
    "bg-transparent text-[var(--kern-color-text)] border-[var(--kern-color-border-strong)] hover:bg-[var(--kern-color-surface)]",
  ghost:
    "bg-transparent text-[var(--kern-color-text-muted)] border-transparent hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]",
  danger:
    "bg-transparent text-[var(--kern-color-danger)] border-[var(--kern-color-border-strong)] hover:border-[var(--kern-color-danger)]",
};

const SIZE_CLASSES: Record<ButtonSize, string> = {
  sm: "h-7 px-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] gap-[var(--kern-space-1)]",
  md: "h-8 px-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] gap-[var(--kern-space-2)]",
};

export function Button({
  variant = "secondary",
  size = "md",
  type = "button",
  disabled = false,
  className,
  onKeyDown,
  ...rest
}: ButtonProps) {
  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>): void {
    onKeyDown?.(event);
    if (event.defaultPrevented || disabled) {
      return;
    }
    if (event.currentTarget.getAttribute("aria-haspopup") !== null) {
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.currentTarget.click();
    }
  }

  return (
    <button
      type={type}
      disabled={disabled}
      onKeyDown={handleKeyDown}
      className={joinClasses(
        "kern-focus-ring inline-flex shrink-0 items-center justify-center rounded-[var(--kern-radius-sm)] border font-medium transition-colors select-none cursor-pointer disabled:cursor-not-allowed disabled:opacity-50",
        VARIANT_CLASSES[variant],
        SIZE_CLASSES[size],
        className,
      )}
      {...rest}
    />
  );
}

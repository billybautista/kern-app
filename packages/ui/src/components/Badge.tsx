import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export type BadgeTone = "neutral" | "success" | "warning" | "danger" | "info";

export interface BadgeProps extends ComponentProps<"span"> {
  tone?: BadgeTone | undefined;
}

const TONE_CLASSES: Record<BadgeTone, string> = {
  neutral:
    "bg-[var(--kern-color-surface)] text-[var(--kern-color-text-muted)] border-[var(--kern-color-border)]",
  success:
    "bg-[color-mix(in_srgb,var(--kern-color-success)_14%,transparent)] text-[var(--kern-color-success)] border-[color-mix(in_srgb,var(--kern-color-success)_36%,transparent)]",
  warning:
    "bg-[color-mix(in_srgb,var(--kern-color-warning)_14%,transparent)] text-[var(--kern-color-warning)] border-[color-mix(in_srgb,var(--kern-color-warning)_36%,transparent)]",
  danger:
    "bg-[color-mix(in_srgb,var(--kern-color-danger)_14%,transparent)] text-[var(--kern-color-danger)] border-[color-mix(in_srgb,var(--kern-color-danger)_36%,transparent)]",
  info: "bg-[color-mix(in_srgb,var(--kern-color-info)_14%,transparent)] text-[var(--kern-color-info)] border-[color-mix(in_srgb,var(--kern-color-info)_36%,transparent)]",
};

export function Badge({ tone = "neutral", className, ...rest }: BadgeProps) {
  return (
    <span
      data-tone={tone}
      className={joinClasses(
        "inline-flex items-center rounded-[var(--kern-radius-full)] border px-[var(--kern-space-2)] py-[2px] text-[length:var(--kern-font-size-xs)] font-medium leading-tight",
        TONE_CLASSES[tone],
        className,
      )}
      {...rest}
    />
  );
}

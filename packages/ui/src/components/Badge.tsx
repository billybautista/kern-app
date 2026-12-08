import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export type BadgeTone = "neutral" | "success" | "warning" | "danger" | "info";

export interface BadgeProps extends ComponentProps<"span"> {
  tone?: BadgeTone | undefined;
}

const TONE_CLASSES: Record<BadgeTone, string> = {
  neutral: "text-[var(--kern-color-text-muted)] before:hidden",
  success:
    "text-[var(--kern-color-success)] before:bg-[var(--kern-color-success)]",
  warning:
    "text-[var(--kern-color-warning)] before:bg-[var(--kern-color-warning)]",
  danger:
    "text-[var(--kern-color-danger)] before:bg-[var(--kern-color-danger)]",
  info: "text-[var(--kern-color-info)] before:bg-[var(--kern-color-info)]",
};

export function Badge({ tone = "neutral", className, ...rest }: BadgeProps) {
  return (
    <span
      data-tone={tone}
      className={joinClasses(
        "inline-flex shrink-0 items-center gap-[var(--kern-space-2)] whitespace-nowrap text-[length:var(--kern-font-size-xs)] leading-tight before:h-1.5 before:w-1.5 before:shrink-0 before:rounded-[var(--kern-radius-full)] before:content-['']",
        TONE_CLASSES[tone],
        className,
      )}
      {...rest}
    />
  );
}

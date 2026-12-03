import { Toggle as RadixToggle } from "radix-ui";
import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export interface ToggleProps extends ComponentProps<typeof RadixToggle.Root> {}

export function Toggle({ className, ...rest }: ToggleProps) {
  return (
    <RadixToggle.Root
      className={joinClasses(
        "kern-focus-ring inline-flex h-8 items-center justify-center gap-[var(--kern-space-1)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] px-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)] transition-colors cursor-pointer hover:border-[var(--kern-color-border-strong)] hover:text-[var(--kern-color-text)] data-[state=on]:border-[var(--kern-color-accent)] data-[state=on]:bg-[color-mix(in_srgb,var(--kern-color-accent)_16%,transparent)] data-[state=on]:text-[var(--kern-color-text)] disabled:cursor-not-allowed disabled:opacity-50",
        className,
      )}
      {...rest}
    />
  );
}

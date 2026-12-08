import { Toggle as RadixToggle } from "radix-ui";
import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export interface ToggleProps extends ComponentProps<typeof RadixToggle.Root> {}

export function Toggle({ className, ...rest }: ToggleProps) {
  return (
    <RadixToggle.Root
      className={joinClasses(
        "kern-focus-ring inline-flex h-8 items-center justify-center gap-[var(--kern-space-1)] rounded-[var(--kern-radius-sm)] border border-transparent bg-transparent px-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text-muted)] transition-colors cursor-pointer hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)] data-[state=on]:bg-[var(--kern-color-surface)] data-[state=on]:text-[var(--kern-color-text)] disabled:cursor-not-allowed disabled:opacity-50",
        className,
      )}
      {...rest}
    />
  );
}

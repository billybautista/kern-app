import { Popover as RadixPopover } from "radix-ui";
import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export type PopoverContentProps = ComponentProps<typeof RadixPopover.Content>;

function PopoverContent({
  className,
  sideOffset = 6,
  ...rest
}: PopoverContentProps) {
  return (
    <RadixPopover.Portal>
      <RadixPopover.Content
        sideOffset={sideOffset}
        collisionPadding={8}
        className={joinClasses(
          "z-50 rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg-elevated)] text-[var(--kern-color-text)] shadow-[var(--kern-shadow-md)]",
          className,
        )}
        {...rest}
      />
    </RadixPopover.Portal>
  );
}

export const Popover = {
  Root: RadixPopover.Root,
  Trigger: RadixPopover.Trigger,
  Content: PopoverContent,
};

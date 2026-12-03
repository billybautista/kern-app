import { DropdownMenu as RadixDropdownMenu } from "radix-ui";
import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export type MenuRootProps = ComponentProps<typeof RadixDropdownMenu.Root>;
export type MenuTriggerProps = ComponentProps<typeof RadixDropdownMenu.Trigger>;
export type MenuContentProps = ComponentProps<typeof RadixDropdownMenu.Content>;
export type MenuItemProps = ComponentProps<typeof RadixDropdownMenu.Item>;
export type MenuSeparatorProps = ComponentProps<
  typeof RadixDropdownMenu.Separator
>;

function MenuContent({ className, sideOffset = 6, ...rest }: MenuContentProps) {
  return (
    <RadixDropdownMenu.Portal>
      <RadixDropdownMenu.Content
        sideOffset={sideOffset}
        className={joinClasses(
          "z-50 min-w-[180px] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-1)] text-[var(--kern-color-text)] shadow-[var(--kern-shadow-md)]",
          className,
        )}
        {...rest}
      />
    </RadixDropdownMenu.Portal>
  );
}

function MenuItem({ className, ...rest }: MenuItemProps) {
  return (
    <RadixDropdownMenu.Item
      className={joinClasses(
        "flex cursor-pointer select-none items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text)] outline-none data-[highlighted]:bg-[var(--kern-color-surface)] data-[highlighted]:text-[var(--kern-color-text)] data-[disabled]:pointer-events-none data-[disabled]:opacity-50",
        className,
      )}
      {...rest}
    />
  );
}

function MenuSeparator({ className, ...rest }: MenuSeparatorProps) {
  return (
    <RadixDropdownMenu.Separator
      className={joinClasses(
        "my-[var(--kern-space-1)] h-px bg-[var(--kern-color-border)]",
        className,
      )}
      {...rest}
    />
  );
}

export const Menu = {
  Root: RadixDropdownMenu.Root,
  Trigger: RadixDropdownMenu.Trigger,
  Content: MenuContent,
  Item: MenuItem,
  Separator: MenuSeparator,
};

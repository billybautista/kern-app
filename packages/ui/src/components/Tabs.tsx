import { Tabs as RadixTabs } from "radix-ui";
import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export type TabsRootProps = ComponentProps<typeof RadixTabs.Root>;
export type TabsListProps = ComponentProps<typeof RadixTabs.List>;
export type TabsTriggerProps = ComponentProps<typeof RadixTabs.Trigger>;
export type TabsContentProps = ComponentProps<typeof RadixTabs.Content>;

function TabsRoot({ className, ...rest }: TabsRootProps) {
  return (
    <RadixTabs.Root
      className={joinClasses(
        "flex flex-col gap-[var(--kern-space-3)]",
        className,
      )}
      {...rest}
    />
  );
}

function TabsList({ className, ...rest }: TabsListProps) {
  return (
    <RadixTabs.List
      className={joinClasses(
        "inline-flex items-center gap-[var(--kern-space-1)] self-start",
        className,
      )}
      {...rest}
    />
  );
}

function TabsTrigger({ className, ...rest }: TabsTriggerProps) {
  return (
    <RadixTabs.Trigger
      className={joinClasses(
        "kern-focus-ring inline-flex items-center justify-center rounded-[var(--kern-radius-sm)] px-[var(--kern-space-3)] h-7 text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text-muted)] transition-colors cursor-pointer hover:text-[var(--kern-color-text)] data-[state=active]:bg-[var(--kern-color-surface)] data-[state=active]:text-[var(--kern-color-text)] disabled:cursor-not-allowed disabled:opacity-50",
        className,
      )}
      {...rest}
    />
  );
}

function TabsContent({ className, ...rest }: TabsContentProps) {
  return (
    <RadixTabs.Content
      className={joinClasses("kern-focus-ring min-h-0 flex-1", className)}
      {...rest}
    />
  );
}

export const Tabs = {
  Root: TabsRoot,
  List: TabsList,
  Trigger: TabsTrigger,
  Content: TabsContent,
};

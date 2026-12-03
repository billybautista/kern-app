import { Dialog as RadixDialog } from "radix-ui";
import type { ComponentProps } from "react";
import { joinClasses } from "../class-names";

export type DialogRootProps = ComponentProps<typeof RadixDialog.Root>;
export type DialogTriggerProps = ComponentProps<typeof RadixDialog.Trigger>;
export type DialogContentProps = ComponentProps<typeof RadixDialog.Content>;
export type DialogTitleProps = ComponentProps<typeof RadixDialog.Title>;
export type DialogDescriptionProps = ComponentProps<
  typeof RadixDialog.Description
>;
export type DialogCloseProps = ComponentProps<typeof RadixDialog.Close>;

function DialogContent({ className, children, ...rest }: DialogContentProps) {
  return (
    <RadixDialog.Portal>
      <RadixDialog.Overlay className="fixed inset-0 z-40 bg-black/60 backdrop-blur-[1px]" />
      <RadixDialog.Content
        className={joinClasses(
          "kern-focus-ring fixed left-1/2 top-1/2 z-50 w-full max-w-lg -translate-x-1/2 -translate-y-1/2 rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-5)] text-[var(--kern-color-text)] shadow-[var(--kern-shadow-lg)]",
          className,
        )}
        {...rest}
      >
        {children}
      </RadixDialog.Content>
    </RadixDialog.Portal>
  );
}

function DialogTitle({ className, ...rest }: DialogTitleProps) {
  return (
    <RadixDialog.Title
      className={joinClasses(
        "text-[length:var(--kern-font-size-lg)] font-semibold text-[var(--kern-color-text)]",
        className,
      )}
      {...rest}
    />
  );
}

function DialogDescription({ className, ...rest }: DialogDescriptionProps) {
  return (
    <RadixDialog.Description
      className={joinClasses(
        "mt-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]",
        className,
      )}
      {...rest}
    />
  );
}

export const Dialog = {
  Root: RadixDialog.Root,
  Trigger: RadixDialog.Trigger,
  Content: DialogContent,
  Title: DialogTitle,
  Description: DialogDescription,
  Close: RadixDialog.Close,
};

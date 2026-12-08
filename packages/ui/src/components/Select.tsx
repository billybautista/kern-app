import { Check, ChevronDown } from "lucide-react";
import { Select as RadixSelect } from "radix-ui";
import type { ReactNode } from "react";
import { joinClasses } from "../class-names";

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean | undefined;
}

export interface SelectProps {
  value?: string | undefined;
  defaultValue?: string | undefined;
  onValueChange?: ((value: string) => void) | undefined;
  options: readonly SelectOption[];
  placeholder?: string | undefined;
  disabled?: boolean | undefined;
  "aria-label"?: string | undefined;
  id?: string | undefined;
  className?: string | undefined;
  title?: string | undefined;
  /** Decorative, before the value. */
  icon?: ReactNode;
}

export function Select({
  value,
  defaultValue,
  onValueChange,
  options,
  placeholder,
  disabled,
  "aria-label": ariaLabel,
  id,
  className,
  title,
  icon,
}: SelectProps) {
  return (
    <RadixSelect.Root
      {...(value !== undefined ? { value } : {})}
      {...(defaultValue !== undefined ? { defaultValue } : {})}
      {...(onValueChange !== undefined ? { onValueChange } : {})}
      {...(disabled !== undefined ? { disabled } : {})}
    >
      <RadixSelect.Trigger
        {...(id !== undefined ? { id } : {})}
        {...(ariaLabel !== undefined ? { "aria-label": ariaLabel } : {})}
        {...(title !== undefined ? { title } : {})}
        className={joinClasses(
          "kern-focus-ring inline-flex h-8 items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border-strong)] bg-transparent px-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text)] transition-colors cursor-pointer hover:bg-[var(--kern-color-surface)] disabled:cursor-not-allowed disabled:opacity-50",
          className,
        )}
      >
        {icon !== undefined ? (
          <span aria-hidden className="shrink-0">
            {icon}
          </span>
        ) : null}
        <span className="min-w-0 truncate">
          <RadixSelect.Value
            {...(placeholder !== undefined ? { placeholder } : {})}
          />
        </span>
        <RadixSelect.Icon
          aria-hidden
          className="shrink-0 text-[var(--kern-color-text-muted)]"
        >
          <ChevronDown size={14} strokeWidth={1.75} />
        </RadixSelect.Icon>
      </RadixSelect.Trigger>
      <RadixSelect.Portal>
        <RadixSelect.Content
          position="popper"
          sideOffset={4}
          className="z-50 min-w-[var(--radix-select-trigger-width)] overflow-hidden rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-1)] text-[var(--kern-color-text)] shadow-[var(--kern-shadow-md)]"
        >
          <RadixSelect.Viewport>
            {options.map((option) => (
              <RadixSelect.Item
                key={option.value}
                value={option.value}
                {...(option.disabled !== undefined
                  ? { disabled: option.disabled }
                  : {})}
                className="relative flex cursor-pointer select-none items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text)] outline-none data-[highlighted]:bg-[var(--kern-color-surface)] data-[disabled]:pointer-events-none data-[disabled]:opacity-50"
              >
                <RadixSelect.ItemText>{option.label}</RadixSelect.ItemText>
                <RadixSelect.ItemIndicator
                  aria-hidden
                  className="text-[var(--kern-color-accent-text)]"
                >
                  <Check size={14} strokeWidth={1.75} />
                </RadixSelect.ItemIndicator>
              </RadixSelect.Item>
            ))}
          </RadixSelect.Viewport>
        </RadixSelect.Content>
      </RadixSelect.Portal>
    </RadixSelect.Root>
  );
}

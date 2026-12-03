import { Tooltip as RadixTooltip } from "radix-ui";
import { createContext, type ReactNode, useContext } from "react";
import { joinClasses } from "../class-names";

const InsideTooltipProviderContext = createContext(false);

export interface TooltipProviderProps {
  children: ReactNode;
  delayDuration?: number | undefined;
}

export function TooltipProvider({
  children,
  delayDuration = 300,
}: TooltipProviderProps) {
  return (
    <InsideTooltipProviderContext value={true}>
      <RadixTooltip.Provider delayDuration={delayDuration}>
        {children}
      </RadixTooltip.Provider>
    </InsideTooltipProviderContext>
  );
}

export interface TooltipProps {
  content: ReactNode;
  children: ReactNode;
  side?: "top" | "right" | "bottom" | "left" | undefined;
  sideOffset?: number | undefined;
  delayDuration?: number | undefined;
  className?: string | undefined;
}

export function Tooltip({
  content,
  children,
  side = "top",
  sideOffset = 6,
  delayDuration,
  className,
}: TooltipProps) {
  const hasProvider = useContext(InsideTooltipProviderContext);

  const body = (
    <RadixTooltip.Root
      {...(delayDuration !== undefined ? { delayDuration } : {})}
    >
      <RadixTooltip.Trigger asChild>{children}</RadixTooltip.Trigger>
      <RadixTooltip.Portal>
        <RadixTooltip.Content
          side={side}
          sideOffset={sideOffset}
          className={joinClasses(
            "z-50 rounded-[var(--kern-radius-sm)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-surface)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text)] shadow-[var(--kern-shadow-md)]",
            className,
          )}
        >
          {content}
        </RadixTooltip.Content>
      </RadixTooltip.Portal>
    </RadixTooltip.Root>
  );

  if (hasProvider) {
    return body;
  }

  return <TooltipProvider>{body}</TooltipProvider>;
}

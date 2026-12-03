import { Toast as RadixToast } from "radix-ui";
import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useRef,
  useState,
} from "react";
import { joinClasses } from "../class-names";

export type ToastTone = "neutral" | "success" | "warning" | "danger" | "info";

export interface ToastOptions {
  title: string;
  description?: string | undefined;
  tone?: ToastTone | undefined;
  duration?: number | undefined;
}

interface ToastItem {
  id: string;
  title: string;
  description?: string | undefined;
  tone: ToastTone;
  duration: number;
  open: boolean;
}

export interface ToastController {
  show: (options: ToastOptions) => string;
}

const ToastContext = createContext<ToastController>({
  show: () => "",
});

const TONE_ACCENT: Record<ToastTone, string> = {
  neutral: "border-l-[var(--kern-color-border-strong)]",
  success: "border-l-[var(--kern-color-success)]",
  warning: "border-l-[var(--kern-color-warning)]",
  danger: "border-l-[var(--kern-color-danger)]",
  info: "border-l-[var(--kern-color-info)]",
};

export interface ToastProviderProps {
  children: ReactNode;
  closeLabel?: string | undefined;
  viewportLabel?: string | undefined;
}

export function ToastProvider({
  children,
  closeLabel = "Cerrar",
  viewportLabel = "Notificaciones",
}: ToastProviderProps) {
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const counterRef = useRef(0);

  const show = useCallback((options: ToastOptions): string => {
    counterRef.current += 1;
    const id = `kern-toast-${counterRef.current}`;
    const item: ToastItem = {
      id,
      title: options.title,
      description: options.description,
      tone: options.tone ?? "neutral",
      duration: options.duration ?? 4500,
      open: true,
    };
    setToasts((prev) => [...prev, item]);
    return id;
  }, []);

  const handleOpenChange = useCallback((id: string, open: boolean) => {
    if (!open) {
      setToasts((prev) => prev.filter((item) => item.id !== id));
    }
  }, []);

  return (
    <ToastContext value={{ show }}>
      <RadixToast.Provider label={viewportLabel}>
        {children}
        {toasts.map((item) => (
          <RadixToast.Root
            key={item.id}
            open={item.open}
            duration={item.duration}
            onOpenChange={(open) => handleOpenChange(item.id, open)}
            data-tone={item.tone}
            className={joinClasses(
              "flex items-start justify-between gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border-strong)] border-l-4 bg-[var(--kern-color-bg-elevated)] p-[var(--kern-space-3)] text-[var(--kern-color-text)] shadow-[var(--kern-shadow-lg)]",
              TONE_ACCENT[item.tone],
            )}
          >
            <div className="flex min-w-0 flex-col gap-[var(--kern-space-1)]">
              <RadixToast.Title className="text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text)]">
                {item.title}
              </RadixToast.Title>
              {item.description !== undefined ? (
                <RadixToast.Description className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                  {item.description}
                </RadixToast.Description>
              ) : null}
            </div>
            <RadixToast.Close
              aria-label={closeLabel}
              className="kern-focus-ring inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[var(--kern-radius-sm)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)] cursor-pointer hover:bg-[var(--kern-color-surface)] hover:text-[var(--kern-color-text)]"
            >
              ×
            </RadixToast.Close>
          </RadixToast.Root>
        ))}
        <RadixToast.Viewport className="fixed bottom-[var(--kern-space-4)] right-[var(--kern-space-4)] z-50 flex w-[360px] max-w-[calc(100vw-2rem)] flex-col gap-[var(--kern-space-2)] outline-none" />
      </RadixToast.Provider>
    </ToastContext>
  );
}

export function useToast(): ToastController {
  return useContext(ToastContext);
}

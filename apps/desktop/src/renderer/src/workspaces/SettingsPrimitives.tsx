import type { ReactNode } from "react";

/** A titled block of rows inside one rounded card. */
export function SettingsGroup({
  title,
  description,
  testId,
  children,
}: {
  title?: string;
  description?: string;
  testId?: string;
  children: ReactNode;
}) {
  return (
    <section
      data-testid={testId}
      aria-label={title}
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      {title !== undefined ? (
        <div className="flex flex-col gap-[var(--kern-space-1)] px-[var(--kern-space-1)]">
          <h3 className="text-[length:var(--kern-font-size-md)] font-medium text-[var(--kern-color-text)]">
            {title}
          </h3>
          {description !== undefined ? (
            <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
              {description}
            </p>
          ) : null}
        </div>
      ) : null}
      <div className="flex flex-col divide-y divide-[var(--kern-color-border)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg-elevated)]">
        {children}
      </div>
    </section>
  );
}

/** Label and help on the left, the control on the right. */
export function SettingsRow({
  title,
  description,
  htmlFor,
  stacked = false,
  children,
}: {
  title: string;
  description?: ReactNode;
  /** Id of the control, so the title labels it. */
  htmlFor?: string;
  /** Puts the control under the text, for wide controls such as inputs. */
  stacked?: boolean;
  children?: ReactNode;
}) {
  const text = (
    <div className="flex min-w-0 flex-col gap-[var(--kern-space-1)]">
      {htmlFor !== undefined ? (
        <label
          htmlFor={htmlFor}
          className="text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text)]"
        >
          {title}
        </label>
      ) : (
        <span className="text-[length:var(--kern-font-size-sm)] font-medium text-[var(--kern-color-text)]">
          {title}
        </span>
      )}
      {description !== undefined ? (
        <div className="text-[length:var(--kern-font-size-xs)] leading-relaxed text-[var(--kern-color-text-muted)]">
          {description}
        </div>
      ) : null}
    </div>
  );

  if (stacked) {
    return (
      <div className="flex flex-col gap-[var(--kern-space-3)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
        {text}
        {children}
      </div>
    );
  }
  return (
    <div className="flex items-center justify-between gap-[var(--kern-space-6)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
      {text}
      {children !== undefined ? (
        <div className="flex shrink-0 items-center gap-[var(--kern-space-2)]">
          {children}
        </div>
      ) : null}
    </div>
  );
}

export function SettingsError({ children }: { children: ReactNode }) {
  return (
    <div
      role="alert"
      className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-danger)] bg-[color-mix(in_srgb,var(--kern-color-danger)_12%,transparent)] px-[var(--kern-space-3)] py-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
    >
      {children}
    </div>
  );
}

export function SettingsHint({ children }: { children: ReactNode }) {
  return (
    <p className="px-[var(--kern-space-4)] py-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
      {children}
    </p>
  );
}

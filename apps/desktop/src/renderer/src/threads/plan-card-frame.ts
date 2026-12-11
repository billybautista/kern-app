/**
 * The frame of a plan card in the chat: a hairline border and air, no fill or
 * shadow. Inside the group that holds the workflow and the Technical Plan the
 * group draws the border, so each card keeps only its padding.
 */
export function planCardFrame(grouped: boolean): string {
  const base =
    "flex w-full flex-col gap-[var(--kern-space-3)] p-[var(--kern-space-5)]";
  return grouped
    ? base
    : `${base} my-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border-strong)]`;
}

/** The group of the workflow and the Technical Plan written for it: one card. */
export const PLAN_GROUP_FRAME =
  "my-[var(--kern-space-3)] flex w-full flex-col divide-y divide-[var(--kern-color-border)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border-strong)] empty:hidden";

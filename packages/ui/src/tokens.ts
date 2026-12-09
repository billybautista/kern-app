export const TOKENS = {
  color: [
    "--kern-color-bg",
    "--kern-color-bg-elevated",
    "--kern-color-bg-sunken",
    "--kern-color-sidebar",
    "--kern-color-surface",
    "--kern-color-border",
    "--kern-color-border-strong",
    "--kern-color-text",
    "--kern-color-text-muted",
    "--kern-color-text-inverse",
    "--kern-color-accent",
    "--kern-color-accent-hover",
    "--kern-color-accent-fg",
    "--kern-color-accent-text",
    "--kern-color-accent-soft",
    "--kern-color-focus",
    "--kern-color-success",
    "--kern-color-warning",
    "--kern-color-danger",
    "--kern-color-info",
  ],
  font: [
    "--kern-font-sans",
    "--kern-font-chat",
    "--kern-font-plan",
    "--kern-font-display",
    "--kern-font-mono",
  ],
  fontSize: [
    "--kern-font-size-xs",
    "--kern-font-size-sm",
    "--kern-font-size-md",
    "--kern-font-size-chat",
    "--kern-font-size-lg",
    "--kern-font-size-xl",
    "--kern-font-size-2xl",
    "--kern-font-size-3xl",
  ],
  space: [
    "--kern-space-1",
    "--kern-space-2",
    "--kern-space-3",
    "--kern-space-4",
    "--kern-space-5",
    "--kern-space-6",
    "--kern-space-7",
    "--kern-space-8",
  ],
  radius: [
    "--kern-radius-sm",
    "--kern-radius-md",
    "--kern-radius-lg",
    "--kern-radius-xl",
    "--kern-radius-full",
  ],
  shadow: ["--kern-shadow-sm", "--kern-shadow-md", "--kern-shadow-lg"],
} as const;

export type TokenGroup = keyof typeof TOKENS;
export type ColorToken = (typeof TOKENS.color)[number];
export type FontToken = (typeof TOKENS.font)[number];
export type FontSizeToken = (typeof TOKENS.fontSize)[number];
export type SpaceToken = (typeof TOKENS.space)[number];
export type RadiusToken = (typeof TOKENS.radius)[number];
export type ShadowToken = (typeof TOKENS.shadow)[number];
export type KernToken = (typeof TOKENS)[TokenGroup][number];

export const ALL_TOKENS: readonly KernToken[] = [
  ...TOKENS.color,
  ...TOKENS.font,
  ...TOKENS.fontSize,
  ...TOKENS.space,
  ...TOKENS.radius,
  ...TOKENS.shadow,
];

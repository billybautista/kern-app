import { Bot } from "lucide-react";
import { type ReactNode, useId } from "react";

/** Accent of each provider, so they are told apart at a glance. */
const COLORS: Record<string, string> = {
  claude: "#d97757",
  codex: "#7c8cff",
  cursor: "#e8e8ea",
  antigravity: "#8ab4f8",
};

/** Rays of different lengths around a centre: a burst, not a plain asterisk. */
const CLAUDE_RAYS = Array.from({ length: 12 }, (_, index) => {
  const angle = (index * Math.PI) / 6;
  const inner = 3.4;
  const outer = index % 2 === 0 ? 10 : 7.6;
  const x = (radius: number) => (12 + Math.cos(angle) * radius).toFixed(2);
  const y = (radius: number) => (12 + Math.sin(angle) * radius).toFixed(2);
  return `M${x(inner)} ${y(inner)}L${x(outer)} ${y(outer)}`;
}).join("");

function Glyph({
  provider,
  gradientId,
}: {
  provider: string;
  gradientId: string;
}): ReactNode {
  switch (provider) {
    case "claude":
      return <path d={CLAUDE_RAYS} strokeWidth={2.2} />;
    case "codex":
      return (
        <>
          <path
            d="M12 2.5 20.2 7.2v9.6L12 21.5l-8.2-4.7V7.2Z"
            fill="currentColor"
            fillOpacity={0.18}
            strokeWidth={1.8}
          />
          <path d="M8.6 9.6 11.2 12l-2.6 2.4M13 14.6h3" strokeWidth={2} />
        </>
      );
    case "cursor":
      return (
        <>
          <path
            d="M12 2.8 20 7.4 12 12 4 7.4Z"
            fill="currentColor"
            fillOpacity={0.95}
            stroke="none"
          />
          <path
            d="M4 7.4 12 12v9.2L4 16.6Z"
            fill="currentColor"
            fillOpacity={0.55}
            stroke="none"
          />
          <path
            d="M20 7.4 12 12v9.2l8-4.6Z"
            fill="currentColor"
            fillOpacity={0.3}
            stroke="none"
          />
        </>
      );
    case "antigravity":
      return (
        <>
          <defs>
            <linearGradient
              id={gradientId}
              x1="4"
              y1="20"
              x2="20"
              y2="4"
              gradientUnits="userSpaceOnUse"
            >
              <stop offset="0" stopColor="#4285f4" />
              <stop offset="0.55" stopColor="#c58af9" />
              <stop offset="1" stopColor="#f6704f" />
            </linearGradient>
          </defs>
          <path
            d="M4 20C6.2 9.5 9 4 12 4s5.8 5.5 8 16"
            stroke={`url(#${gradientId})`}
            strokeWidth={3}
          />
          <path
            d="M8.2 14.5h7.6"
            stroke={`url(#${gradientId})`}
            strokeWidth={2.4}
          />
        </>
      );
    default:
      return null;
  }
}

/**
 * Own drawing for each provider: Kern does not ship their logos. With `tile`
 * the glyph sits on a soft rounded square in its colour.
 */
export function ProviderIcon({
  provider,
  size = 16,
  tile = false,
}: {
  provider: string;
  size?: number;
  tile?: boolean;
}) {
  const gradientId = useId();
  const color = COLORS[provider];
  const glyph =
    color === undefined ? (
      <Bot aria-hidden size={size} strokeWidth={1.75} />
    ) : (
      <svg
        aria-hidden
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeLinecap="round"
        strokeLinejoin="round"
        className="shrink-0"
        style={{ color }}
      >
        <Glyph provider={provider} gradientId={gradientId} />
      </svg>
    );
  if (!tile) {
    return glyph;
  }
  const box = Math.round(size * 1.75);
  return (
    <span
      aria-hidden
      className="flex shrink-0 items-center justify-center rounded-[28%]"
      style={{
        width: box,
        height: box,
        background: `color-mix(in srgb, ${color ?? "currentColor"} 16%, transparent)`,
        boxShadow: `inset 0 0 0 1px color-mix(in srgb, ${color ?? "currentColor"} 32%, transparent)`,
      }}
    >
      {glyph}
    </span>
  );
}

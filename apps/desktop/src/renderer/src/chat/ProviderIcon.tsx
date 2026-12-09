import { Bot } from "lucide-react";

const PATHS: Record<string, string> = {
  // A burst of rays.
  claude: "M12 3v18M3 12h18M5.6 5.6l12.8 12.8M18.4 5.6 5.6 18.4",
  // A prompt inside a hexagon.
  codex:
    "M12 2.5 20.2 7.2v9.6L12 21.5l-8.2-4.7V7.2ZM8.5 9.5l2.5 2.5-2.5 2.5M13 14.5h3",
  // A pointer.
  cursor: "M5 3.5 19.5 11l-6.2 2.3L11 19.5Z",
  // An arch with nothing under it.
  antigravity: "M4 20C6 9 9 4 12 4s6 5 8 16M8 14h8",
};

/** Accent of each provider, so they are told apart at a glance. */
const COLORS: Record<string, string> = {
  claude: "#d97757",
  codex: "#6ea8fe",
  cursor: "#e5e5e5",
  antigravity: "#8ab4f8",
};

/** Own drawing for each provider: Kern does not ship their logos. */
export function ProviderIcon({
  provider,
  size = 16,
}: {
  provider: string;
  size?: number;
}) {
  const path = PATHS[provider];
  if (path === undefined) {
    return <Bot aria-hidden size={size} strokeWidth={1.75} />;
  }
  return (
    <svg
      aria-hidden
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      className="shrink-0"
      style={{ color: COLORS[provider] }}
    >
      <path d={path} />
    </svg>
  );
}

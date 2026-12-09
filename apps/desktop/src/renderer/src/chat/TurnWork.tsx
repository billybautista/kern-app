import { ChevronDown, ChevronRight, FilePen, Terminal } from "lucide-react";
import type { ChatChangesResult } from "protocol-ts";
import { useState } from "react";
import { useI18n } from "../i18n";
import { openDiffPanel } from "../state/right-panel-focus";
import { type FileEntry, type LiveTurn, reasoningOf } from "./live-turn";
import { MetricsBlock, ToolBlock } from "./turn-detail-blocks";

const COMMAND_TOOL = /command|bash|shell|exec/i;
const ROW =
  "flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";
const FILES_SHOWN = 3;

export function formatDuration(seconds: number): string {
  return seconds < 60
    ? `${seconds}s`
    : `${Math.floor(seconds / 60)}min ${seconds % 60}s`;
}

function uniqueFiles(files: readonly FileEntry[]): FileEntry[] {
  const byPath = new Map<string, FileEntry>();
  for (const file of files) {
    byPath.set(file.path, file);
  }
  return [...byPath.values()];
}

/** Line counts of a file the agent touched, found in what git reports. */
function statsOf(
  changes: ChatChangesResult | null,
  path: string,
): { path: string; additions: number; deletions: number } | null {
  const found = changes?.files.find(
    (file) => path === file.path || path.endsWith(`/${file.path}`),
  );
  return found ?? null;
}

export function LineCounts({
  additions,
  deletions,
}: {
  additions: number;
  deletions: number;
}) {
  return (
    <span className="shrink-0 font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)]">
      <span className="text-[var(--kern-color-success)]">+{additions}</span>{" "}
      <span className="text-[var(--kern-color-danger)]">-{deletions}</span>
    </span>
  );
}

function splitPath(path: string): { dir: string; name: string } {
  const cut = path.lastIndexOf("/");
  return cut === -1
    ? { dir: "", name: path }
    : { dir: path.slice(0, cut + 1), name: path.slice(cut + 1) };
}

/** What the agent is doing now, one quiet row per kind of work. */
export function WorkRows({ live }: { live: LiveTurn }) {
  const { t } = useI18n();
  const commands = live.tools.filter((tool) => COMMAND_TOOL.test(tool.name));
  const others = live.tools.filter((tool) => !COMMAND_TOOL.test(tool.name));
  const commandsRunning = commands.some((tool) => tool.status === "running");
  const lastFile = uniqueFiles(live.files).at(-1);
  const busy = live.tools.some((tool) => tool.status === "running");
  const thinking =
    live.reasoningDraft.length > 0 || (!busy && live.draftText.length === 0);

  return (
    <ul
      data-testid="work-rows"
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      {commands.length > 0 ? (
        <li className={ROW}>
          <Terminal aria-hidden size={14} strokeWidth={1.75} />
          {commandsRunning
            ? t("chat.work.runningCommands")
            : t("chat.work.ranCommands")}
        </li>
      ) : null}
      {others.map((tool) => (
        <li key={tool.callId} className={ROW}>
          <Terminal aria-hidden size={14} strokeWidth={1.75} />
          <span className="truncate">{tool.name}</span>
        </li>
      ))}
      {lastFile !== undefined ? (
        <li className={ROW}>
          <FilePen aria-hidden size={14} strokeWidth={1.75} />
          <span className="truncate">
            {t("chat.work.editing", { name: splitPath(lastFile.path).name })}
          </span>
        </li>
      ) : null}
      {thinking ? <li className={ROW}>{t("chat.work.thinking")}</li> : null}
    </ul>
  );
}

/** Closed header above the answer: how long the agent worked and what it did. */
export function WorkedSummary({ turn }: { turn: LiveTurn }) {
  const { t } = useI18n();
  const seconds = turn.clock?.elapsedSeconds ?? 0;
  const reasoning = reasoningOf(turn);
  const showMetrics =
    turn.metrics.inputTokens !== null ||
    turn.metrics.outputTokens !== null ||
    turn.metrics.costUsd !== null;
  return (
    <details data-testid="worked-summary" className="mb-[var(--kern-space-3)]">
      <summary className="kern-focus-ring flex cursor-pointer items-center gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
        {t("chat.work.worked", { time: formatDuration(seconds) })}
        <ChevronRight
          aria-hidden
          size={14}
          strokeWidth={1.75}
          className="[details[open]_&]:rotate-90"
        />
      </summary>
      <div className="mt-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-3)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-3)]">
        {reasoning.length > 0 ? (
          <p className="whitespace-pre-wrap text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {reasoning}
          </p>
        ) : null}
        {turn.plan.length > 0 ? (
          <ul className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
            {turn.plan.map((entry, index) => (
              // Entries have no identity: the plan is replaced whole.
              // biome-ignore lint/suspicious/noArrayIndexKey: see above
              <li key={index}>{entry.text}</li>
            ))}
          </ul>
        ) : null}
        {turn.tools.map((tool) => (
          <ToolBlock key={tool.callId} tool={tool} />
        ))}
        {showMetrics ? <MetricsBlock metrics={turn.metrics} /> : null}
      </div>
    </details>
  );
}

/** The files the agent changed in the turn, under the answer. */
export function EditedFilesCard({
  files,
  changes,
}: {
  files: readonly FileEntry[];
  changes: ChatChangesResult | null;
}) {
  const { t } = useI18n();
  const [all, setAll] = useState(false);
  const unique = uniqueFiles(files);
  if (unique.length === 0) {
    return null;
  }
  const rows = unique.map((file) => ({
    file,
    stats: statsOf(changes, file.path),
  }));
  const withStats = rows.flatMap((row) =>
    row.stats === null ? [] : [row.stats],
  );
  const totals = {
    additions: withStats.reduce((sum, stats) => sum + stats.additions, 0),
    deletions: withStats.reduce((sum, stats) => sum + stats.deletions, 0),
  };
  const shown = all ? rows : rows.slice(0, FILES_SHOWN);
  const hidden = rows.length - shown.length;
  return (
    <section
      data-testid="edited-files"
      aria-label={t("chat.edited.heading")}
      className="mt-[var(--kern-space-3)] overflow-hidden rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)]"
    >
      <div className="flex items-center justify-between gap-[var(--kern-space-3)] px-[var(--kern-space-4)] py-[var(--kern-space-3)]">
        <h3 className="text-[length:var(--kern-font-size-sm)] font-medium">
          {unique.length === 1
            ? t("chat.edited.one")
            : t("chat.edited.many", { count: unique.length })}
        </h3>
        {withStats.length > 0 ? <LineCounts {...totals} /> : null}
      </div>
      <ul className="border-t border-[var(--kern-color-border)]">
        {shown.map(({ file, stats }) => {
          const { dir, name } = splitPath(stats?.path ?? file.path);
          return (
            <li key={file.path}>
              <button
                type="button"
                onClick={() => openDiffPanel(stats?.path ?? file.path)}
                className="kern-focus-ring flex w-full cursor-pointer items-center justify-between gap-[var(--kern-space-3)] px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-sm)] hover:bg-[var(--kern-color-surface)]"
              >
                <span className="min-w-0 truncate">
                  <span className="text-[var(--kern-color-text-muted)]">
                    {dir}
                  </span>
                  {name}
                </span>
                {stats !== null ? (
                  <LineCounts
                    additions={stats.additions}
                    deletions={stats.deletions}
                  />
                ) : (
                  <span className="shrink-0 text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                    {t(`chat.files.${file.kind}`)}
                  </span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
      {unique.length > FILES_SHOWN ? (
        <button
          type="button"
          onClick={() => setAll((value) => !value)}
          className="kern-focus-ring flex w-full items-center gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] px-[var(--kern-space-4)] py-[var(--kern-space-2)] text-left text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)] hover:bg-[var(--kern-color-surface)]"
        >
          {all
            ? t("chat.edited.showLess")
            : t("chat.edited.showMore", { count: hidden })}
          <ChevronDown
            aria-hidden
            size={14}
            strokeWidth={1.75}
            className={all ? "rotate-180" : ""}
          />
        </button>
      ) : null}
    </section>
  );
}

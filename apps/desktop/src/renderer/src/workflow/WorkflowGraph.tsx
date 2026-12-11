import {
  Bot,
  Check,
  Code2,
  Compass,
  FlaskConical,
  Hexagon,
  RotateCcw,
  ScanEye,
  Search,
  Stamp,
  X,
} from "lucide-react";
import {
  type ReactNode,
  type RefObject,
  useEffect,
  useRef,
  useState,
} from "react";
import { useI18n } from "../i18n";
import {
  ROLE_CAPTION_KEYS,
  ROLE_TONES,
  type WorkflowRole,
} from "./workflow-roles";

export type WorkflowNodeState =
  | "pending"
  | "running"
  | "done"
  | "failed"
  | "skipped";

export interface WorkflowNode {
  /** Unique in the graph; what `selectedId` and `onSelect` speak of. */
  id: string;
  /** The id of the step in its workflow, when it is not `id`. */
  stepId?: string | undefined;
  name: string;
  role: WorkflowRole;
  /** Short mono tag beside the name, such as what the agent may do. */
  tag?: string | undefined;
  /** One line under the name: who runs the step, or what it does now. */
  detail: string;
  /** How many rules of its own the step follows. */
  rules: number;
  /** Differs from the workflow it comes from (a plan's own choice). */
  changed?: boolean | undefined;
  /** Switched off: it keeps its place, faded. */
  off?: boolean | undefined;
  /** When the step fails the work goes back to `to`, at most `max` times. */
  loop?: { to: string; max: number } | null | undefined;
  state?: WorkflowNodeState | undefined;
  /** Kern steps and approvals take less room than an agent. */
  compact?: boolean | undefined;
}

const ROLE_ICONS: Record<WorkflowRole, typeof Bot> = {
  analyst: Search,
  architect: Compass,
  developer: Code2,
  tester: FlaskConical,
  reviewer: ScanEye,
  approval: Stamp,
  kern: Hexagon,
  agent: Bot,
};

const NODE_REM = 9.5;
const COMPACT_REM = 7;
const TRAILING_REM = 9;
const LINE = "bg-[var(--kern-color-border-strong)]";
const CAPTION =
  "font-[family-name:var(--kern-font-mono)] text-[length:var(--kern-font-size-xs)] uppercase tracking-[0.14em] text-[var(--kern-color-text-muted)]";
const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";

function tint(tone: string, percent: number): string {
  return `color-mix(in srgb, ${tone} ${percent}%, transparent)`;
}

const AVATAR_SIZES = {
  sm: { box: "size-8", icon: 15 },
  md: { box: "size-9", icon: 18 },
  lg: { box: "size-16", icon: 28 },
  xl: { box: "size-24", icon: 40 },
} as const;

/** One silhouette per role, so agents are told apart before their name is read. */
const SOLID_SHAPES: Record<WorkflowRole, string> = {
  analyst: "rounded-[38%_62%_55%_45%/50%_40%_60%_50%]",
  architect: "rounded-[28%_28%_50%_28%]",
  developer: "rounded-[50%_50%_28%_50%]",
  tester: "rounded-[28%_50%_28%_50%]",
  reviewer: "rounded-[50%_28%_50%_28%]",
  approval: "rounded-[var(--kern-radius-full)]",
  kern: "rounded-[30%]",
  agent: "rounded-[42%]",
};

/** The glyph of a role on its tone; the same in the graph and the panels. */
export function RoleAvatar({
  role,
  state,
  size = "md",
  solid = false,
}: {
  role: WorkflowRole;
  state?: WorkflowNodeState | undefined;
  size?: keyof typeof AVATAR_SIZES;
  /** A filled silhouette in the role's colour, for where the agent is the subject. */
  solid?: boolean;
}) {
  const Icon = ROLE_ICONS[role];
  const tone = ROLE_TONES[role];
  const shape = solid
    ? SOLID_SHAPES[role]
    : role === "approval"
      ? "rounded-[var(--kern-radius-full)]"
      : "rounded-[var(--kern-radius-lg)]";
  return (
    <span
      aria-hidden
      data-role={role}
      className={`relative flex shrink-0 items-center justify-center ${shape} ${
        AVATAR_SIZES[size].box
      } ${state === "running" ? "animate-pulse" : ""}`}
      style={
        solid
          ? { color: "var(--kern-color-bg)", background: tone }
          : {
              color: tone,
              background: tint(tone, 14),
              boxShadow: `inset 0 0 0 1px ${tint(tone, 34)}`,
            }
      }
    >
      <Icon size={AVATAR_SIZES[size].icon} strokeWidth={1.75} />
      {state === "done" || state === "failed" ? (
        <span
          className="absolute -right-1 -bottom-1 flex size-4 items-center justify-center rounded-[var(--kern-radius-full)] border border-[var(--kern-color-bg)] text-[var(--kern-color-text-inverse)]"
          style={{
            background:
              state === "done"
                ? "var(--kern-color-success)"
                : "var(--kern-color-danger)",
          }}
        >
          {state === "done" ? (
            <Check size={10} strokeWidth={3} />
          ) : (
            <X size={10} strokeWidth={3} />
          )}
        </span>
      ) : null}
    </span>
  );
}

/** The bus every step hangs from, and the drop line down to the step. */
function Connector({
  first,
  last,
  edge,
}: {
  first: boolean;
  last: boolean;
  /** The line reaches the left edge, where the rows of a long tree meet. */
  edge: boolean;
}) {
  return (
    <>
      <span
        aria-hidden
        className={`absolute top-0 h-px ${LINE}`}
        style={{ left: first && !edge ? "50%" : 0, right: last ? "50%" : 0 }}
      />
      <span
        aria-hidden
        className={`absolute top-0 left-1/2 h-[var(--kern-space-4)] w-px ${LINE}`}
      />
    </>
  );
}

/** Pixels in one rem, to compare the frame with the steps' widths. */
function remPx(): number {
  const size = Number.parseFloat(
    getComputedStyle(document.documentElement).fontSize,
  );
  return Number.isFinite(size) && size > 0 ? size : 16;
}

/** The width of the frame, once known; `null` before (or without a layout). */
function useFrameWidth(frame: RefObject<HTMLDivElement | null>): number | null {
  const [width, setWidth] = useState<number | null>(null);
  useEffect(() => {
    const element = frame.current;
    if (element === null || typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(([entry]) => {
      const next = entry?.contentRect.width ?? 0;
      setWidth(next > 0 ? next : null);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [frame]);
  return width;
}

/**
 * The steps split in rows that fit `room` (in rem), in order; one row when the
 * room is unknown. Each row holds at least one step.
 */
export function rowsThatFit(
  widths: readonly number[],
  room: number | null,
): number[][] {
  if (room === null) {
    return [widths.map((_, index) => index)];
  }
  const rows: number[][] = [];
  let row: number[] = [];
  let used = 0;
  widths.forEach((itemWidth, index) => {
    if (row.length > 0 && used + itemWidth > room) {
      rows.push(row);
      row = [];
      used = 0;
    }
    row.push(index);
    used += itemWidth;
  });
  if (row.length > 0) {
    rows.push(row);
  }
  return rows;
}

/**
 * A workflow as a tree: Kern on top and every step hanging from one line, in
 * the order they run, each with its role, who runs it and its rules. It only
 * draws: choosing a step, moving it and what each step can change belong to
 * whoever renders it, through `onSelect`, `onReorder` and `actions`.
 */
export function WorkflowGraph({
  nodes,
  label,
  root,
  selectedId,
  onSelect,
  onReorder,
  canMove,
  actions,
  trailing,
  listTestId,
  nodeTestId,
}: {
  nodes: readonly WorkflowNode[];
  label: string;
  /** Name on top of the tree; none hides it. */
  root?: string | undefined;
  selectedId?: string | null | undefined;
  onSelect?: ((id: string) => void) | undefined;
  /** Dragging a step, or the arrow keys on it, moves it. */
  onReorder?: ((from: number, to: number) => void) | undefined;
  canMove?: ((index: number) => boolean) | undefined;
  /** Controls under a step (shown on hover, focus or when chosen). */
  actions?: ((node: WorkflowNode, index: number) => ReactNode) | undefined;
  /** One more place at the end of the line, such as adding a step. */
  trailing?: ReactNode;
  listTestId?: string | undefined;
  nodeTestId?: string | undefined;
}) {
  const { t } = useI18n();
  const dragFrom = useRef<number | null>(null);
  const frame = useRef<HTMLDivElement | null>(null);
  const width = useFrameWidth(frame);
  const widths = [
    ...nodes.map((node) => (node.compact === true ? COMPACT_REM : NODE_REM)),
    ...(trailing === undefined ? [] : [TRAILING_REM]),
  ];
  const room = width === null ? null : width / remPx();
  const rows = rowsThatFit(widths, room);
  // Every row of a long tree keeps one scale, the one that fills its widest
  // row, so a short last row does not stretch its steps.
  const widestRem = Math.max(
    ...rows.map((row) =>
      row.reduce((sum, index) => sum + (widths[index] ?? 0), 0),
    ),
  );
  const scale = rows.length > 1 && room !== null ? room / widestRem : null;
  const flexOf = (rem: number) =>
    scale === null ? `${rem} 1 0` : `0 0 ${rem * scale}rem`;
  const minRem = Math.max(NODE_REM, ...widths);
  const movable = (index: number) =>
    onReorder !== undefined && (canMove?.(index) ?? true);

  const renderNode = (
    node: WorkflowNode,
    index: number,
    first: boolean,
    last: boolean,
    edge: boolean,
  ) => {
    const selected = node.id === selectedId;
    const compact = node.compact === true;
    const body = (
      <>
        <span className={`${CAPTION} max-w-full truncate whitespace-nowrap`}>
          {index + 1} · {t(ROLE_CAPTION_KEYS[node.role])}
        </span>
        <RoleAvatar
          role={node.role}
          state={node.state}
          size={compact ? "sm" : "md"}
        />
        <span className="flex max-w-full items-baseline justify-center gap-[var(--kern-space-1)]">
          <span
            className={`truncate font-medium ${
              compact
                ? "text-[length:var(--kern-font-size-sm)]"
                : "text-[length:var(--kern-font-size-md)]"
            }`}
          >
            {node.name}
          </span>
          {node.tag !== undefined && node.tag !== "" ? (
            <span
              className={`${MUTED} shrink-0 font-[family-name:var(--kern-font-mono)]`}
            >
              {node.tag}
            </span>
          ) : null}
        </span>
        <span className={`${MUTED} max-w-full truncate`}>
          {node.off === true ? t("workflow.graph.off") : node.detail}
        </span>
        {node.rules > 0 ||
        node.changed === true ||
        (node.loop != null && node.loop.to !== "") ? (
          <span className="flex flex-wrap justify-center gap-[var(--kern-space-1)]">
            {node.rules > 0 ? (
              <span
                data-testid="workflow-node-rules"
                className={`${MUTED} rounded-[var(--kern-radius-full)] bg-[var(--kern-color-surface)] px-[var(--kern-space-2)]`}
              >
                {node.rules === 1
                  ? t("workflow.graph.rule")
                  : t("workflow.graph.rules", { count: node.rules })}
              </span>
            ) : null}
            {node.changed === true ? (
              <span
                data-testid="workflow-node-changed"
                className="rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent-soft)] px-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-accent-text)]"
              >
                {t("workflow.graph.changed")}
              </span>
            ) : null}
            {node.loop != null && node.loop.to !== "" ? (
              <span
                className={`${MUTED} inline-flex items-center gap-[2px]`}
                title={t("workflow.graph.loop", {
                  step: node.loop.to,
                  count: node.loop.max,
                })}
              >
                <RotateCcw aria-hidden size={11} strokeWidth={2} />
                {node.loop.to} ×{node.loop.max}
              </span>
            ) : null}
          </span>
        ) : null}
      </>
    );
    const bodyClass = `kern-focus-ring flex w-full flex-col items-center gap-[var(--kern-space-1)] rounded-[var(--kern-radius-lg)] px-[var(--kern-space-2)] py-[var(--kern-space-2)] text-center ${
      selected
        ? "bg-[var(--kern-color-surface)] shadow-[inset_0_0_0_1px_var(--kern-color-accent-text)]"
        : onSelect !== undefined
          ? "hover:bg-[var(--kern-color-surface)]"
          : ""
    }`;
    return (
      <li
        key={node.id}
        data-testid={nodeTestId}
        data-step-id={node.stepId ?? node.id}
        data-selected={selected ? "true" : undefined}
        draggable={movable(index)}
        onDragStart={(event) => {
          event.dataTransfer?.setData("text/plain", node.id);
          dragFrom.current = index;
        }}
        onDragOver={(event) => {
          if (onReorder !== undefined) {
            event.preventDefault();
          }
        }}
        onDrop={(event) => {
          event.preventDefault();
          const from = dragFrom.current;
          dragFrom.current = null;
          if (from !== null && from !== index && movable(from)) {
            onReorder?.(from, index);
          }
        }}
        className={`group/node relative flex min-w-0 flex-col items-center gap-[var(--kern-space-1)] px-[var(--kern-space-1)] pt-[var(--kern-space-4)] ${
          node.off === true ? "opacity-50" : ""
        }`}
        style={{
          flex: flexOf(compact ? COMPACT_REM : NODE_REM),
        }}
      >
        <Connector first={first} last={last} edge={edge} />
        {onSelect !== undefined ? (
          <button
            type="button"
            data-testid={
              nodeTestId === undefined ? undefined : `${nodeTestId}-select`
            }
            aria-pressed={selected}
            className={bodyClass}
            onClick={() => onSelect(node.id)}
            onKeyDown={(event) => {
              if (!movable(index)) {
                return;
              }
              if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
                event.preventDefault();
                onReorder?.(index, index - 1);
              } else if (
                event.key === "ArrowRight" ||
                event.key === "ArrowDown"
              ) {
                event.preventDefault();
                onReorder?.(index, index + 1);
              }
            }}
          >
            {body}
          </button>
        ) : (
          <div className={bodyClass}>{body}</div>
        )}
        {actions !== undefined ? (
          <div
            className={`flex items-center gap-[2px] transition-opacity group-hover/node:opacity-100 focus-within:opacity-100 ${
              selected ? "opacity-100" : "opacity-0"
            }`}
          >
            {actions(node, index)}
          </div>
        ) : null}
      </li>
    );
  };
  const renderTrailing = (first: boolean, edge: boolean) => (
    <li
      key="trailing"
      className="relative flex min-w-0 flex-col items-center px-[var(--kern-space-1)] pt-[var(--kern-space-4)]"
      style={{ flex: flexOf(TRAILING_REM) }}
    >
      <Connector first={first} last edge={edge} />
      <div className="flex w-full flex-col items-center gap-[var(--kern-space-1)] py-[var(--kern-space-2)]">
        {trailing}
      </div>
    </li>
  );

  return (
    <div ref={frame} className="overflow-x-auto pb-[var(--kern-space-1)]">
      <div className="w-full" style={{ minWidth: `${minRem}rem` }}>
        {root !== undefined ? (
          <div aria-hidden className="flex flex-col items-center">
            <span
              className={`${CAPTION} rounded-[var(--kern-radius-full)] border border-[var(--kern-color-border-strong)] px-[var(--kern-space-3)] py-[var(--kern-space-1)]`}
            >
              {root}
            </span>
            <span className={`h-[var(--kern-space-4)] w-px ${LINE}`} />
          </div>
        ) : null}
        <section aria-label={label} data-testid={listTestId}>
          {rows.map((row, rowIndex) => (
            <ol
              key={row[0] ?? rowIndex}
              className={`flex ${
                rows.length > 1 && rowIndex < rows.length - 1
                  ? `border-l border-[var(--kern-color-border-strong)] pb-[var(--kern-space-4)]`
                  : ""
              }`}
            >
              {row.map((index, at) => {
                const first = at === 0;
                const last = at === row.length - 1;
                const edge = rows.length > 1;
                const node = nodes[index];
                return node === undefined
                  ? renderTrailing(first, edge)
                  : renderNode(node, index, first, last, edge);
              })}
            </ol>
          ))}
        </section>
      </div>
    </div>
  );
}

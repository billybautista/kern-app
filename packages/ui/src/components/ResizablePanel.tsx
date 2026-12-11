import {
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  useRef,
  useState,
} from "react";
import { joinClasses } from "../class-names";

export interface ResizablePanelProps {
  side: "left" | "right";
  width: number;
  minWidth: number;
  maxWidth: number;
  step?: number | undefined;
  onWidthChange: (width: number) => void;
  ariaLabel: string;
  children: ReactNode;
  className?: string | undefined;
  "data-testid"?: string | undefined;
}

function clampWidth(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(value)));
}

export function ResizablePanel({
  side,
  width,
  minWidth,
  maxWidth,
  step = 16,
  onWidthChange,
  ariaLabel,
  children,
  className,
  "data-testid": testId,
}: ResizablePanelProps) {
  const [dragWidth, setDragWidth] = useState<number | null>(null);
  const dragStateRef = useRef<{
    pointerId: number;
    startX: number;
    startWidth: number;
    latestWidth: number;
  } | null>(null);

  const effectiveWidth = clampWidth(dragWidth ?? width, minWidth, maxWidth);

  function computeDraggedWidth(startWidth: number, deltaX: number): number {
    const signedDelta = side === "right" ? -deltaX : deltaX;
    return clampWidth(startWidth + signedDelta, minWidth, maxWidth);
  }

  function handlePointerDown(event: PointerEvent<HTMLDivElement>): void {
    if (event.button !== 0) {
      return;
    }
    event.preventDefault();
    const initial = clampWidth(width, minWidth, maxWidth);
    dragStateRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startWidth: initial,
      latestWidth: initial,
    };
    setDragWidth(initial);
    if (typeof event.currentTarget.setPointerCapture === "function") {
      try {
        event.currentTarget.setPointerCapture(event.pointerId);
      } catch {
        // jsdom or synthetic events may not register active pointer IDs
      }
    }
  }

  function handlePointerMove(event: PointerEvent<HTMLDivElement>): void {
    const state = dragStateRef.current;
    if (state === null || state.pointerId !== event.pointerId) {
      return;
    }
    const next = computeDraggedWidth(
      state.startWidth,
      event.clientX - state.startX,
    );
    state.latestWidth = next;
    setDragWidth(next);
  }

  function finishDrag(
    event: PointerEvent<HTMLDivElement>,
    commit: boolean,
  ): void {
    const state = dragStateRef.current;
    if (state === null || state.pointerId !== event.pointerId) {
      return;
    }
    const finalWidth = state.latestWidth;
    dragStateRef.current = null;
    setDragWidth(null);
    if (typeof event.currentTarget.releasePointerCapture === "function") {
      try {
        event.currentTarget.releasePointerCapture(event.pointerId);
      } catch {
        // ignore if pointer was not captured
      }
    }
    if (commit) {
      onWidthChange(finalWidth);
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    let next: number | null = null;
    if (event.key === "ArrowLeft") {
      next = clampWidth(
        effectiveWidth + (side === "right" ? step : -step),
        minWidth,
        maxWidth,
      );
    } else if (event.key === "ArrowRight") {
      next = clampWidth(
        effectiveWidth + (side === "right" ? -step : step),
        minWidth,
        maxWidth,
      );
    } else if (event.key === "Home") {
      next = minWidth;
    } else if (event.key === "End") {
      next = maxWidth;
    }

    if (next !== null) {
      event.preventDefault();
      onWidthChange(next);
    }
  }

  const separator = (
    // biome-ignore lint/a11y/useSemanticElements: interactive vertical splitter requires focusable role="separator" per WAI-ARIA pattern
    <div
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label={ariaLabel}
      aria-valuenow={effectiveWidth}
      aria-valuemin={minWidth}
      aria-valuemax={maxWidth}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={(event) => finishDrag(event, true)}
      onPointerCancel={(event) => finishDrag(event, false)}
      onKeyDown={handleKeyDown}
      className={joinClasses(
        "kern-focus-ring group relative w-1 shrink-0 cursor-col-resize select-none bg-transparent transition-colors hover:bg-[var(--kern-color-accent-text)]",
        dragWidth !== null && "bg-[var(--kern-color-accent-text)]",
      )}
    >
      <span
        aria-hidden
        className={joinClasses(
          "pointer-events-none absolute inset-y-0 left-1/2 w-px -translate-x-1/2 group-hover:bg-[var(--kern-color-accent-text)]",
          side === "right" ? "bg-[var(--kern-color-border)]" : "bg-transparent",
        )}
      />
    </div>
  );

  return (
    <div className="flex h-full min-h-0 shrink-0">
      {side === "right" ? separator : null}
      <aside
        data-testid={testId}
        style={{ width: `${effectiveWidth}px` }}
        className={joinClasses(
          "flex h-full min-h-0 shrink-0 flex-col bg-[var(--kern-color-bg)]",
          className,
        )}
      >
        {children}
      </aside>
      {side === "left" ? separator : null}
    </div>
  );
}

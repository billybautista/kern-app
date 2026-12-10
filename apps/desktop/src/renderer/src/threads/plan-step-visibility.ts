import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

// The plan's own confirm buttons that are on screen right now. While one is,
// the bar over the composer would only repeat it.
const inView = new Set<symbol>();
const listeners = new Set<() => void>();

function changed(): void {
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Whether a confirm button of the plan is on screen. */
export function usePlanStepButtonInView(): boolean {
  return useSyncExternalStore(subscribe, () => inView.size > 0);
}

/**
 * Reports whether the confirm button it is attached to is on screen. Returns
 * the ref callback to give the button.
 */
export function useReportPlanStepButton(): (
  element: HTMLElement | null,
) => void {
  const [element, setElement] = useState<HTMLElement | null>(null);
  useEffect(() => {
    if (element === null) {
      return;
    }
    const token = Symbol("plan-step-button");
    const observer = new IntersectionObserver(([entry]) => {
      if (entry?.isIntersecting === true) {
        inView.add(token);
      } else {
        inView.delete(token);
      }
      changed();
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      if (inView.delete(token)) {
        changed();
      }
    };
  }, [element]);
  return useCallback((next: HTMLElement | null) => setElement(next), []);
}

import { type RefObject, useLayoutEffect, useRef } from "react";

const GLIDE_MS = 280;
const GLIDE_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";

/**
 * When `layoutKey` changes, the element is already in its new place: slide it
 * from where it was so the jump between the home and the conversation reads as
 * one movement instead of a cut.
 */
export function useComposerGlide(
  ref: RefObject<HTMLElement | null>,
  layoutKey: unknown,
): void {
  const lastTop = useRef<number | null>(null);
  const lastKey = useRef<unknown>(layoutKey);
  useLayoutEffect(() => {
    const element = ref.current;
    if (element === null) {
      return;
    }
    const top = element.getBoundingClientRect().top;
    const previous = lastTop.current;
    const changed = lastKey.current !== layoutKey;
    lastKey.current = layoutKey;
    lastTop.current = top;
    if (
      !changed ||
      previous === null ||
      typeof element.animate !== "function"
    ) {
      return;
    }
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      return;
    }
    const delta = previous - top;
    if (Math.abs(delta) < 2) {
      return;
    }
    element.animate(
      [{ transform: `translateY(${delta}px)` }, { transform: "translateY(0)" }],
      { duration: GLIDE_MS, easing: GLIDE_EASING },
    );
  });
}

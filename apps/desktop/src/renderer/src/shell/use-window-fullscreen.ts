import { useEffect, useState } from "react";

/**
 * True in macOS full screen, where the traffic lights are hidden and the title
 * bar needs no room for them. The web build never reports it.
 */
export function useWindowFullscreen(): boolean {
  const [fullscreen, setFullscreen] = useState(false);
  useEffect(() => {
    const system = window.kern?.system;
    if (system === undefined) {
      return;
    }
    let active = true;
    void system.isFullscreen().then((value) => {
      if (active) {
        setFullscreen(value);
      }
    });
    const off = system.onFullscreenChange(setFullscreen);
    return () => {
      active = false;
      off();
    };
  }, []);
  return fullscreen;
}

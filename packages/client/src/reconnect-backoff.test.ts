import { describe, expect, it } from "vitest";
import {
  computeReconnectDelayMs,
  resolveBackoffConfig,
} from "./reconnect-backoff";

describe("reconnect-backoff", () => {
  it("uses initial delay for attempt 0 @AC-1", () => {
    const config = resolveBackoffConfig({
      initialMs: 100,
      maxMs: 1000,
      factor: 2,
      jitter: 0,
    });
    expect(computeReconnectDelayMs(0, config, () => 0.5)).toBe(100);
  });

  it("grows exponentially and caps at maxMs @AC-1", () => {
    const config = resolveBackoffConfig({
      initialMs: 100,
      maxMs: 500,
      factor: 2,
      jitter: 0,
    });
    expect(computeReconnectDelayMs(1, config, () => 0.5)).toBe(200);
    expect(computeReconnectDelayMs(5, config, () => 0.5)).toBe(500);
  });

  it("applies jitter within bounds @AC-1", () => {
    const config = resolveBackoffConfig({
      initialMs: 1000,
      maxMs: 5000,
      factor: 2,
      jitter: 0.2,
    });
    const delay = computeReconnectDelayMs(0, config, () => 1);
    expect(delay).toBeGreaterThanOrEqual(800);
    expect(delay).toBeLessThanOrEqual(1200);
  });
});

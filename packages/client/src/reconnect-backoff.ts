export interface ReconnectBackoffConfig {
  initialMs: number;
  maxMs: number;
  factor: number;
  jitter: number;
}

const DEFAULT_CONFIG: ReconnectBackoffConfig = {
  initialMs: 250,
  maxMs: 5000,
  factor: 2,
  jitter: 0.2,
};

export type RandomFn = () => number;

export function resolveBackoffConfig(
  partial?: Partial<ReconnectBackoffConfig>,
): ReconnectBackoffConfig {
  return {
    initialMs: partial?.initialMs ?? DEFAULT_CONFIG.initialMs,
    maxMs: partial?.maxMs ?? DEFAULT_CONFIG.maxMs,
    factor: partial?.factor ?? DEFAULT_CONFIG.factor,
    jitter: partial?.jitter ?? DEFAULT_CONFIG.jitter,
  };
}

/**
 * Exponential backoff with jitter. Attempt is 0-based (first retry after failure).
 */
export function computeReconnectDelayMs(
  attempt: number,
  config: ReconnectBackoffConfig,
  random: RandomFn = Math.random,
): number {
  const cappedAttempt = Math.max(0, attempt);
  const base = Math.min(
    config.initialMs * config.factor ** cappedAttempt,
    config.maxMs,
  );
  const spread = base * config.jitter;
  const offset = (random() * 2 - 1) * spread;
  const delay = Math.round(base + offset);
  return Math.min(Math.max(0, delay), config.maxMs);
}

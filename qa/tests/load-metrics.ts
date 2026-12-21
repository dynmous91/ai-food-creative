export type Sample = { user: number; elapsedMs: number; status: number; correct: boolean; error?: string; method?: string };

export function percentile(values: number[], fraction: number): number | null {
  if (!values.length) return null;
  const sorted = [...values].sort((a,b) => a-b);
  return sorted[Math.max(0, Math.ceil(sorted.length * fraction) - 1)];
}

export function summarize(samples: Sample[], durationMs: number, limitMs: number | null) {
  const valid = samples.filter(s => s.status >= 200 && s.status < 300 && s.correct);
  const times = valid.map(s => s.elapsedMs);
  const p95 = percentile(times, .95);
  return {
    total: samples.length, successful: valid.length, failed: samples.length - valid.length,
    httpErrors: samples.filter(s => s.status < 200 || s.status >= 300).length,
    invalidResponses: samples.filter(s => s.status >= 200 && s.status < 300 && !s.correct).length,
    errorRate: samples.length ? (samples.length - valid.length) / samples.length : 1,
    p50Ms: percentile(times,.5), p95Ms: p95, p99Ms: percentile(times,.99),
    maxMs: percentile(times,1), durationMs, successfulRequestsPerSecond: durationMs > 0 ? valid.length * 1000/durationMs : 0,
    limitMs, methods: Object.fromEntries([...new Set(valid.map(s => s.method).filter(Boolean))].map(m => [m, valid.filter(s => s.method === m).length])),
    passed: samples.length > 0 && valid.length === samples.length && p95 !== null && (limitMs === null || p95 <= limitMs),
  };
}

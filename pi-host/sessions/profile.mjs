import module from 'node:module';

export const profileEnabled = process.env.FOLIO_PI_STARTUP_PROFILE === '1';

const PREFIX = '[pi-startup-profile] ';

export function emitProfile(event) {
  if (!profileEnabled) return;
  process.stderr.write(`${PREFIX}${JSON.stringify({ ...event, tMs: roundMs(performance.now()) })}\n`);
}

export function roundMs(value) {
  return Math.round(value * 1000) / 1000;
}

export function recordSpan(name, startMs, endMs = performance.now(), extra) {
  if (!profileEnabled) return;
  emitProfile({
    type: 'span',
    name,
    startMs: roundMs(startMs),
    endMs: roundMs(endMs),
    ms: roundMs(endMs - startMs),
    ...(extra ?? {}),
  });
}

export async function measureAsync(name, fn, extra) {
  if (!profileEnabled) return fn();
  const startMs = performance.now();
  try {
    return await fn();
  } finally {
    recordSpan(name, startMs, performance.now(), extra);
  }
}

export function measureSync(name, fn, extra) {
  if (!profileEnabled) return fn();
  const startMs = performance.now();
  try {
    return fn();
  } finally {
    recordSpan(name, startMs, performance.now(), extra);
  }
}

export async function measureParallel(groupName, entries) {
  if (!profileEnabled) return Promise.all(entries.map(entry => entry.run()));
  const groupStart = performance.now();
  const items = [];
  const results = await Promise.all(entries.map(async entry => {
    const startMs = performance.now();
    const value = await entry.run();
    const endMs = performance.now();
    items.push({
      name: entry.name,
      startMs: roundMs(startMs),
      endMs: roundMs(endMs),
      ms: roundMs(endMs - startMs),
    });
    return value;
  }));
  const groupEnd = performance.now();
  items.sort((a, b) => a.endMs - b.endMs);
  emitProfile({
    type: 'parallel',
    name: groupName,
    startMs: roundMs(groupStart),
    endMs: roundMs(groupEnd),
    wallMs: roundMs(groupEnd - groupStart),
    items,
  });
  return results;
}

export function sampleResources(phase, extra) {
  if (!profileEnabled) return;
  const mem = process.memoryUsage();
  const ru = process.resourceUsage();
  const userCpuMs = roundMs(ru.userCPUTime / 1000);
  const systemCpuMs = roundMs(ru.systemCPUTime / 1000);
  emitProfile({
    type: 'resources',
    phase,
    rssBytes: mem.rss,
    heapUsedBytes: mem.heapUsed,
    heapTotalBytes: mem.heapTotal,
    externalBytes: mem.external,
    arrayBuffersBytes: mem.arrayBuffers,
    maxRssKiB: ru.maxRSS,
    userCpuMs,
    systemCpuMs,
    totalCpuMs: roundMs(userCpuMs + systemCpuMs),
    ...(extra ?? {}),
  });
}

export function emitMeta(piVersion) {
  if (!profileEnabled) return;
  const cacheDir = typeof module.getCompileCacheDir === 'function' ? module.getCompileCacheDir() : undefined;
  emitProfile({
    type: 'meta',
    nodeVersion: process.version,
    piVersion: piVersion ?? null,
    compileCacheEnabled: Boolean(cacheDir),
  });
}

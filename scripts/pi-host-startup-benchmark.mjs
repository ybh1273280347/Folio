import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import readline from 'node:readline';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';

const PROFILE_PREFIX = '[pi-startup-profile] ';

function parseArgs(argv) {
  const options = {
    coldRuns: 3,
    warmRuns: 3,
    modelsModes: ['local', 'http'],
    modelsDelayMs: 0,
    historyDirs: 20,
    historyFilesPerDir: 5,
    historyPayloadBytes: 160_000,
    chunkCount: 16,
    chunkBytes: 128,
    host: fileURLToPath(new URL('../pi-host/host.mjs', import.meta.url)),
    out: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = () => argv[++i];
    if (arg === '--cold-runs') options.coldRuns = Number(next());
    else if (arg === '--warm-runs') options.warmRuns = Number(next());
    else if (arg === '--models-modes') options.modelsModes = next().split(',').filter(Boolean);
    else if (arg === '--models-delay-ms') options.modelsDelayMs = Number(next());
    else if (arg === '--history-dirs') options.historyDirs = Number(next());
    else if (arg === '--history-files-per-dir') options.historyFilesPerDir = Number(next());
    else if (arg === '--history-payload-bytes') options.historyPayloadBytes = Number(next());
    else if (arg === '--host') options.host = path.resolve(next());
    else if (arg === '--out') options.out = path.resolve(next());
    else throw new Error(`Unknown argument: ${arg}`);
  }
  return options;
}

function roundMs(value) {
  return value === undefined || value === null ? null : Math.round(value * 1000) / 1000;
}

function median(values) {
  const nums = values.filter(v => typeof v === 'number' && Number.isFinite(v)).sort((a, b) => a - b);
  if (!nums.length) return null;
  const mid = Math.floor(nums.length / 2);
  return roundMs(nums.length % 2 ? nums[mid] : (nums[mid - 1] + nums[mid]) / 2);
}

function projectKey(cwd) {
  return fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase();
}

function createFixture({ modelsMode, baseUrl, historyDirs, historyFilesPerDir, historyPayloadBytes, includeHistory = true }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-pi-startup-bench-'));
  const agentDir = path.join(root, 'agent');
  const userData = path.join(root, 'user-data');
  const cwd = path.join(root, 'project');
  fs.mkdirSync(agentDir, { recursive: true });
  fs.mkdirSync(userData, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });

  if (includeHistory) {
    const fixturePayload = 'x'.repeat(historyPayloadBytes);
    for (let i = 0; i < historyDirs; i += 1) {
      const dir = path.join(agentDir, 'sessions', `project-${i}`);
      fs.mkdirSync(dir, { recursive: true });
      for (let j = 0; j < historyFilesPerDir; j += 1) {
        const timestamp = new Date(Date.now() - (i * 10 + j) * 1000).toISOString();
        const header = { type: 'session', version: 3, id: `s-${i}-${j}`, timestamp, cwd: i ? root : cwd };
        const entry = {
          type: 'message',
          id: 'abc12345',
          parentId: null,
          timestamp,
          message: { role: 'user', content: 'benchmark history message', timestamp: Date.now() },
        };
        fs.writeFileSync(
          path.join(dir, `${j}.jsonl`),
          [
            header,
            entry,
            { type: 'custom', id: 'def12345', parentId: entry.id, customType: 'fixture', data: fixturePayload },
          ].map(v => JSON.stringify(v)).join('\n') + '\n',
        );
      }
    }
  }

  if (modelsMode === 'local') {
    fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({
      providers: {
        magpie: {
          baseUrl: `${baseUrl}/v1`,
          api: 'openai-completions',
          apiKey: 'bench-secret-key-should-not-leak',
          models: [{
            id: 'benchmark-model',
            name: 'benchmark-model',
            reasoning: false,
            input: ['text'],
            contextWindow: 200000,
            maxTokens: 32768,
            cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
          }],
        },
      },
    }));
  }

  fs.writeFileSync(
    path.join(agentDir, 'settings.json'),
    JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'benchmark-model' }),
  );

  return { root, agentDir, userData, cwd };
}

async function startMockServer({ chunkCount, chunkBytes, modelsDelayMs }) {
  const chunkText = 'x'.repeat(chunkBytes);
  const stats = { modelsRequests: 0, completionRequests: 0 };
  const server = http.createServer(async (req, res) => {
    for await (const _chunk of req) {}
    if (req.method === 'GET' && req.url === '/v1/models') {
      stats.modelsRequests += 1;
      if (modelsDelayMs > 0) await new Promise(resolve => setTimeout(resolve, modelsDelayMs));
      res.writeHead(200, { 'Content-Type': 'application/json', Connection: 'close' });
      res.end(JSON.stringify({
        object: 'list',
        data: [{ id: 'benchmark-model', name: 'benchmark-model', object: 'model' }],
      }));
      return;
    }
    stats.completionRequests += 1;
    res.writeHead(200, { 'Content-Type': 'text/event-stream', Connection: 'close' });
    for (let i = 0; i < chunkCount; i += 1) {
      res.write(`data: ${JSON.stringify({
        id: 'bench',
        choices: [{ index: 0, delta: { content: chunkText }, finish_reason: null }],
      })}\n\n`);
    }
    res.end(`data: ${JSON.stringify({
      id: 'bench',
      choices: [{ index: 0, delta: {}, finish_reason: 'stop' }],
    })}\n\ndata: [DONE]\n\n`);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return {
    server,
    stats,
    expectedText: chunkText.repeat(chunkCount),
    baseUrl: `http://127.0.0.1:${server.address().port}`,
  };
}

function summarizeProfile(events, forbiddenSubstrings) {
  let meta = null;
  const spans = [];
  const parallels = [];
  const resources = [];
  for (const raw of events) {
    for (const forbidden of forbiddenSubstrings) {
      if (forbidden && raw.line.includes(forbidden)) {
        throw new Error(`Profile line leaked forbidden data (${forbidden.slice(0, 12)}...): ${raw.line}`);
      }
    }
    const ev = raw.event;
    if (ev.type === 'meta') meta = ev;
    else if (ev.type === 'span') spans.push(ev);
    else if (ev.type === 'parallel') parallels.push(ev);
    else if (ev.type === 'resources') resources.push(ev);
  }

  const firstSpan = name => spans.find(s => s.name === name)?.ms ?? null;
  const spansByName = name => spans.filter(s => s.name === name);
  const runtimeParallel = parallels.find(p => p.name === 'runtime_imports') ?? null;
  const firstRecordSpans = {};
  const secondRecordSpans = {};

  const recordStarts = [];
  const createRecordEvents = spansByName('create_record');
  for (const cr of createRecordEvents) {
    recordStarts.push({ startMs: cr.startMs, endMs: cr.endMs, ordinal: cr.ordinal, ms: cr.ms, runtimeCacheHit: cr.runtimeCacheHit });
  }
  const collectInside = (window) => {
    if (!window) return null;
    const inside = {};
    for (const s of spans) {
      if (s.name === 'create_record') continue;
      if (s.startMs >= window.startMs - 0.05 && s.endMs <= window.endMs + 0.05) {
        if (inside[s.name] === undefined) inside[s.name] = s.ms;
        else if (Array.isArray(inside[s.name])) inside[s.name].push(s.ms);
        else inside[s.name] = [inside[s.name], s.ms];
      }
    }
    return {
      totalMs: window.ms,
      runtimeCacheHit: window.runtimeCacheHit,
      spans: inside,
    };
  };

  Object.assign(firstRecordSpans, collectInside(recordStarts[0]) ?? {});
  Object.assign(secondRecordSpans, collectInside(recordStarts[1]) ?? {});

  const peakRssBytes = resources.reduce((max, r) => Math.max(max, r.rssBytes ?? 0), 0);
  const peakMaxRssKiB = resources.reduce((max, r) => Math.max(max, r.maxRssKiB ?? 0), 0);
  const steady = resources.at(-1) ?? null;

  return {
    meta,
    hostStaticImportsMs: firstSpan('host_static_imports'),
    hostImportSessionManagerMs: firstSpan('host_import_session_manager'),
    hostImportConfigMs: firstSpan('host_import_config'),
    hostStorageImportsMs: firstSpan('host_storage_imports'),
    hostBootReadyMs: firstSpan('host_boot_ready'),
    runtimeImports: runtimeParallel ? {
      wallMs: runtimeParallel.wallMs,
      items: runtimeParallel.items,
    } : null,
    firstCreateRecord: recordStarts[0] ? firstRecordSpans : null,
    secondCreateRecord: recordStarts[1] ? secondRecordSpans : null,
    resources: {
      byPhase: resources,
      peakRssMiB: roundMs(peakRssBytes / (1024 * 1024)),
      peakMaxRssMiB: roundMs(peakMaxRssKiB / 1024),
      steadyRssMiB: steady ? roundMs(steady.rssBytes / (1024 * 1024)) : null,
      steadyHeapUsedMiB: steady ? roundMs(steady.heapUsedBytes / (1024 * 1024)) : null,
      userCpuMs: steady?.userCpuMs ?? null,
      systemCpuMs: steady?.systemCpuMs ?? null,
      totalCpuMs: steady?.totalCpuMs ?? null,
    },
  };
}

async function runHostSession({ host, fixture, baseUrl, cacheDir, scenarioFn }) {
  const env = {
    ...process.env,
    NODE_COMPILE_CACHE: cacheDir,
    PI_CODING_AGENT_DIR: fixture.agentDir,
    FOLIO_USER_DATA: fixture.userData,
    FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }),
    FOLIO_PI_STARTUP_PROFILE: '1',
  };
  delete env.FOLIO_BENCH_HOST;

  const startedAt = performance.now();
  const child = spawn(process.execPath, [host], { env, windowsHide: true });
  const pending = new Map();
  const promptMeasures = new Map();
  const profileEvents = [];
  let nonProfileStderr = '';
  let requestSeq = 0;

  readline.createInterface({ input: child.stderr }).on('line', line => {
    if (line.startsWith(PROFILE_PREFIX)) {
      profileEvents.push({ line, event: JSON.parse(line.slice(PROFILE_PREFIX.length)) });
    } else {
      nonProfileStderr += `${line}\n`;
    }
  });

  readline.createInterface({ input: child.stdout }).on('line', line => {
    if (line.includes(PROFILE_PREFIX)) {
      throw new Error(`Protocol stdout polluted with profile output: ${line}`);
    }
    const event = JSON.parse(line);
    if (event.type === 'response' && pending.has(event.requestId)) {
      const deferred = pending.get(event.requestId);
      pending.delete(event.requestId);
      deferred.resolve({ event, receivedAt: performance.now() });
    }
    const pm = promptMeasures.get(event.sessionId);
    if (pm && event.type === 'message_update') {
      const t = event.assistantMessageEvent?.type;
      if (pm.firstTextAt === undefined && (t === 'text_start' || t === 'text_delta')) {
        pm.firstTextAt = performance.now();
      }
    }
    if (pm && event.type === 'agent_settled' && pm.settledAt === undefined) {
      pm.settledAt = performance.now();
    }
  });

  child.on('exit', code => {
    for (const waiter of pending.values()) {
      waiter.reject(new Error(`Pi host exited early (${code}): ${nonProfileStderr}`));
    }
  });

  const pKey = projectKey(fixture.cwd);
  function command(fields) {
    const requestId = `startup-${++requestSeq}`;
    const deferred = Promise.withResolvers();
    pending.set(requestId, deferred);
    child.stdin.write(`${JSON.stringify({
      routeId: 'startup-bench',
      requestId,
      cwd: fixture.cwd,
      projectKey: pKey,
      ...fields,
    })}\n`);
    return deferred.promise;
  }

  try {
    const scenarioResult = await scenarioFn({ command, startedAt, promptMeasures });
    // Let Node 24 Windows libuv/undici handles finish closing before host triggers process.exit(0).
    // All scenario timings are already captured above.
    await new Promise(resolve => setTimeout(resolve, 100));
    const exited = once(child, 'exit');
    child.stdin.end();
    const [exitCode] = await exited;
    const reachedBeforeExit = profileEvents.some(e => e.event.type === 'resources' && e.event.phase === 'before_exit');
    const isKnownNode24WinExitRace = exitCode === 3221226505
      && reachedBeforeExit
      && nonProfileStderr.includes('UV_HANDLE_CLOSING');
    if (exitCode !== 0 && !isKnownNode24WinExitRace) {
      throw new Error(`Pi host exited with code ${exitCode}: ${nonProfileStderr}`);
    }
    const forbidden = [
      'bench-secret-key-should-not-leak',
      'SECRET_PROMPT_SENTINEL',
      fixture.root,
      fixture.cwd,
      fixture.agentDir,
      fixture.userData,
    ];
    return {
      ...scenarioResult,
      profile: summarizeProfile(profileEvents, forbidden),
      nonProfileStderr: nonProfileStderr.trim() || null,
    };
  } catch (error) {
    child.kill();
    throw error;
  }
}

async function runDirectNewScenario({ host, fixture, mock, cacheDir }) {
  const beforeModelsReqs = mock.stats.modelsRequests;
  const result = await runHostSession({
    host,
    fixture,
    baseUrl: mock.baseUrl,
    cacheDir,
    scenarioFn: async ({ command, startedAt, promptMeasures }) => {
      const created = await command({ type: 'create_session' });
      if (!created.event.success) throw new Error(created.event.error);
      const createDoneAt = created.receivedAt;
      const sessionId = created.event.data.sessionId;

      const snapStart = performance.now();
      const snapshot = await command({ type: 'snapshot', sessionId });
      if (!snapshot.event.success) throw new Error(snapshot.event.error);
      const snapDoneAt = snapshot.receivedAt;

      const promptStart = performance.now();
      const pm = { startedAt: promptStart, firstTextAt: undefined, settledAt: undefined };
      promptMeasures.set(sessionId, pm);
      const promptRes = await command({
        type: 'prompt',
        sessionId,
        message: 'SECRET_PROMPT_SENTINEL first turn',
      });
      if (!promptRes.event.success) throw new Error(promptRes.event.error);
      const afterSnap = await command({ type: 'snapshot', sessionId });
      const lastText = afterSnap.event.data?.messages?.at(-1)?.content?.[0]?.text;
      if (lastText !== mock.expectedText) {
        throw new Error('First-turn simulated response mismatch');
      }

      // Second new session in the same warm host process
      const secondStart = performance.now();
      const created2 = await command({ type: 'create_session' });
      if (!created2.event.success) throw new Error(created2.event.error);
      const secondCreateMs = created2.receivedAt - secondStart;
      const snap2Start = performance.now();
      const snap2 = await command({ type: 'snapshot', sessionId: created2.event.data.sessionId });
      if (!snap2.event.success) throw new Error(snap2.event.error);
      const secondSnapMs = snap2.receivedAt - snap2Start;

      // Hot reopen of first (now persisted on disk) session
      const rel = await command({ type: 'release', sessionId });
      if (!rel.event.success) throw new Error(rel.event.error);
      const hotStart = performance.now();
      const hotSnap = await command({ type: 'snapshot', sessionId });
      if (!hotSnap.event.success) throw new Error(hotSnap.event.error);
      const hotReopenMs = hotSnap.receivedAt - hotStart;

      return {
        metrics: {
          spawnToCreateSessionMs: roundMs(createDoneAt - startedAt),
          createSessionToSnapshotMs: roundMs(snapDoneAt - snapStart),
          spawnToFirstSnapshotMs: roundMs(snapDoneAt - startedAt),
          firstPromptTtftMs: pm.firstTextAt !== undefined ? roundMs(pm.firstTextAt - promptStart) : null,
          firstPromptSettledMs: pm.settledAt !== undefined ? roundMs(pm.settledAt - promptStart) : null,
          spawnToFirstTextMs: pm.firstTextAt !== undefined ? roundMs(pm.firstTextAt - startedAt) : null,
          secondNewCreateMs: roundMs(secondCreateMs),
          secondNewSnapshotMs: roundMs(secondSnapMs),
          secondNewTotalMs: roundMs(secondCreateMs + secondSnapMs),
          hotReopenSnapshotMs: roundMs(hotReopenMs),
        },
      };
    },
  });
  result.metrics.httpModelsRequests = mock.stats.modelsRequests - beforeModelsReqs;
  return result;
}

async function runDirectHistoryScenario({ host, fixture, mock, cacheDir }) {
  const beforeModelsReqs = mock.stats.modelsRequests;
  const result = await runHostSession({
    host,
    fixture,
    baseUrl: mock.baseUrl,
    cacheDir,
    scenarioFn: async ({ command, startedAt, promptMeasures }) => {
      const snap = await command({ type: 'snapshot', sessionId: 's-0-0' });
      if (!snap.event.success || snap.event.data?.messages?.[0]?.content !== 'benchmark history message') {
        throw new Error(snap.event.error ?? 'Missing history message');
      }
      const snapDoneAt = snap.receivedAt;

      const promptStart = performance.now();
      const pm = { startedAt: promptStart, firstTextAt: undefined, settledAt: undefined };
      promptMeasures.set('s-0-0', pm);
      const promptRes = await command({
        type: 'prompt',
        sessionId: 's-0-0',
        message: 'SECRET_PROMPT_SENTINEL history turn',
      });
      if (!promptRes.event.success) throw new Error(promptRes.event.error);

      const rel = await command({ type: 'release', sessionId: 's-0-0' });
      if (!rel.event.success) throw new Error(rel.event.error);
      const hotStart = performance.now();
      const hotSnap = await command({ type: 'snapshot', sessionId: 's-0-0' });
      if (!hotSnap.event.success) throw new Error(hotSnap.event.error);

      return {
        metrics: {
          spawnToFirstHistorySnapshotMs: roundMs(snapDoneAt - startedAt),
          firstPromptTtftMs: pm.firstTextAt !== undefined ? roundMs(pm.firstTextAt - promptStart) : null,
          firstPromptSettledMs: pm.settledAt !== undefined ? roundMs(pm.settledAt - promptStart) : null,
          spawnToFirstTextMs: pm.firstTextAt !== undefined ? roundMs(pm.firstTextAt - startedAt) : null,
          hotReopenSnapshotMs: roundMs(hotSnap.receivedAt - hotStart),
        },
      };
    },
  });
  result.metrics.httpModelsRequests = mock.stats.modelsRequests - beforeModelsReqs;
  return result;
}

async function runAuditGapScenario({ host, fixture, mock, cacheDir }) {
  const beforeModelsReqs = mock.stats.modelsRequests;
  const result = await runHostSession({
    host,
    fixture,
    baseUrl: mock.baseUrl,
    cacheDir,
    scenarioFn: async ({ command, startedAt }) => {
      const ready = await command({ type: 'create_session' });
      if (!ready.event.success) throw new Error(ready.event.error);
      const readyMs = ready.receivedAt - startedAt;

      const listMs = [];
      for (let i = 0; i < 6; i += 1) {
        const t = performance.now();
        const res = await command({ type: 'list_sessions' });
        listMs.push(roundMs(res.receivedAt - t));
        if (!res.event.success || res.event.data?.sessions?.length !== 6) {
          throw new Error(`Unexpected list_sessions result: ${JSON.stringify(res.event)}`);
        }
      }

      const switchMs = [];
      for (const sessionId of ['s-0-0', 's-0-1', 's-0-0', 's-0-1']) {
        const t = performance.now();
        const snap = await command({ type: 'snapshot', sessionId });
        switchMs.push(roundMs(snap.receivedAt - t));
        if (!snap.event.success) throw new Error(snap.event.error);
        const rel = await command({ type: 'release', sessionId });
        if (!rel.event.success) throw new Error(rel.event.error);
      }

      return {
        metrics: {
          readyMs: roundMs(readyMs),
          firstListMs: listMs[0],
          repeatListMedianMs: median(listMs.slice(1)),
          firstHistoryOpenMs: switchMs[0],
          secondHistoryOpenMs: switchMs[1],
          readyPlusFirstOpenMs: roundMs(readyMs + switchMs[0]),
          hotReopenMedianMs: median(switchMs.slice(2)),
        },
      };
    },
  });
  result.metrics.httpModelsRequests = mock.stats.modelsRequests - beforeModelsReqs;
  return result;
}

function summarizeGroup(runs) {
  const pick = fn => median(runs.map(fn));
  const firstRunMeta = runs[0]?.directNew?.profile?.meta ?? null;
  const runtimeItemNames = runs[0]?.directNew?.profile?.runtimeImports?.items?.map(i => i.name) ?? [];
  const runtimeItemsMedian = {};
  for (const name of runtimeItemNames) {
    runtimeItemsMedian[name] = pick(r =>
      r.directNew.profile.runtimeImports?.items?.find(i => i.name === name)?.ms);
  }
  const collectSpanMedians = (getRecord) => {
    const keys = new Set();
    for (const r of runs) {
      const spans = getRecord(r)?.spans ?? {};
      for (const k of Object.keys(spans)) keys.add(k);
    }
    const out = {};
    for (const k of [...keys].sort()) {
      out[k] = pick(r => {
        const v = getRecord(r)?.spans?.[k];
        return Array.isArray(v) ? v[0] : v;
      });
    }
    return out;
  };

  return {
    meta: firstRunMeta,
    runCount: runs.length,
    continuousDirectNew: {
      spawnToCreateSessionMs: pick(r => r.directNew.metrics.spawnToCreateSessionMs),
      createSessionToSnapshotMs: pick(r => r.directNew.metrics.createSessionToSnapshotMs),
      spawnToFirstSnapshotMs: pick(r => r.directNew.metrics.spawnToFirstSnapshotMs),
      firstPromptTtftMs: pick(r => r.directNew.metrics.firstPromptTtftMs),
      firstPromptSettledMs: pick(r => r.directNew.metrics.firstPromptSettledMs),
      spawnToFirstTextMs: pick(r => r.directNew.metrics.spawnToFirstTextMs),
      secondNewCreateMs: pick(r => r.directNew.metrics.secondNewCreateMs),
      secondNewSnapshotMs: pick(r => r.directNew.metrics.secondNewSnapshotMs),
      secondNewTotalMs: pick(r => r.directNew.metrics.secondNewTotalMs),
      hotReopenSnapshotMs: pick(r => r.directNew.metrics.hotReopenSnapshotMs),
      httpModelsRequests: pick(r => r.directNew.metrics.httpModelsRequests),
      resources: {
        peakRssMiB: pick(r => r.directNew.profile.resources.peakRssMiB),
        peakMaxRssMiB: pick(r => r.directNew.profile.resources.peakMaxRssMiB),
        steadyRssMiB: pick(r => r.directNew.profile.resources.steadyRssMiB),
        steadyHeapUsedMiB: pick(r => r.directNew.profile.resources.steadyHeapUsedMiB),
        userCpuMs: pick(r => r.directNew.profile.resources.userCpuMs),
        systemCpuMs: pick(r => r.directNew.profile.resources.systemCpuMs),
        totalCpuMs: pick(r => r.directNew.profile.resources.totalCpuMs),
      },
      breakdown: {
        hostStaticImportsMs: pick(r => r.directNew.profile.hostStaticImportsMs),
        hostImportSessionManagerMs: pick(r => r.directNew.profile.hostImportSessionManagerMs),
        hostImportConfigMs: pick(r => r.directNew.profile.hostImportConfigMs),
        hostStorageImportsMs: pick(r => r.directNew.profile.hostStorageImportsMs),
        hostBootReadyMs: pick(r => r.directNew.profile.hostBootReadyMs),
        runtimeImportsWallMs: pick(r => r.directNew.profile.runtimeImports?.wallMs),
        runtimeImportsItemsMs: runtimeItemsMedian,
        firstCreateRecordTotalMs: pick(r => r.directNew.profile.firstCreateRecord?.totalMs),
        firstCreateRecordSpansMs: collectSpanMedians(r => r.directNew.profile.firstCreateRecord),
        secondCreateRecordTotalMs: pick(r => r.directNew.profile.secondCreateRecord?.totalMs),
        secondCreateRecordSpansMs: collectSpanMedians(r => r.directNew.profile.secondCreateRecord),
      },
    },
    continuousDirectHistory: {
      spawnToFirstHistorySnapshotMs: pick(r => r.directHistory.metrics.spawnToFirstHistorySnapshotMs),
      firstPromptTtftMs: pick(r => r.directHistory.metrics.firstPromptTtftMs),
      firstPromptSettledMs: pick(r => r.directHistory.metrics.firstPromptSettledMs),
      spawnToFirstTextMs: pick(r => r.directHistory.metrics.spawnToFirstTextMs),
      hotReopenSnapshotMs: pick(r => r.directHistory.metrics.hotReopenSnapshotMs),
      resources: {
        peakMaxRssMiB: pick(r => r.directHistory.profile.resources.peakMaxRssMiB),
        steadyRssMiB: pick(r => r.directHistory.profile.resources.steadyRssMiB),
        totalCpuMs: pick(r => r.directHistory.profile.resources.totalCpuMs),
      },
    },
    auditGapFlow: {
      readyMs: pick(r => r.auditGap.metrics.readyMs),
      firstListMs: pick(r => r.auditGap.metrics.firstListMs),
      repeatListMedianMs: pick(r => r.auditGap.metrics.repeatListMedianMs),
      firstHistoryOpenMs: pick(r => r.auditGap.metrics.firstHistoryOpenMs),
      secondHistoryOpenMs: pick(r => r.auditGap.metrics.secondHistoryOpenMs),
      readyPlusFirstOpenMs: pick(r => r.auditGap.metrics.readyPlusFirstOpenMs),
      hotReopenMedianMs: pick(r => r.auditGap.metrics.hotReopenMedianMs),
      resources: {
        peakMaxRssMiB: pick(r => r.auditGap.profile.resources.peakMaxRssMiB),
        steadyRssMiB: pick(r => r.auditGap.profile.resources.steadyRssMiB),
        totalCpuMs: pick(r => r.auditGap.profile.resources.totalCpuMs),
      },
    },
  };
}

async function executeRun({ options, modelsMode, mock, cacheDir, sharedAuditFixture }) {
  const fixtureNew = createFixture({ modelsMode, baseUrl: mock.baseUrl, ...options, includeHistory: false });
  const fixtureHistory = createFixture({
    modelsMode,
    baseUrl: mock.baseUrl,
    historyDirs: 2,
    historyFilesPerDir: 3,
    historyPayloadBytes: 4096,
    includeHistory: true,
  });
  try {
    // Each scenario uses its own cache sub-dir if cold so scenario 1 does not warm scenario 2/3.
    const cacheFor = (name) => {
      if (!cacheDir.perScenario) return cacheDir.path;
      const sub = path.join(cacheDir.path, name);
      fs.mkdirSync(sub, { recursive: true });
      return sub;
    };
    const directNew = await runDirectNewScenario({ host: options.host, fixture: fixtureNew, mock, cacheDir: cacheFor('direct-new') });
    const directHistory = await runDirectHistoryScenario({ host: options.host, fixture: fixtureHistory, mock, cacheDir: cacheFor('direct-history') });
    // auditGap only reads history files (no prompts/edits) so it can safely reuse the per-mode read-only history fixture.
    const auditGap = await runAuditGapScenario({ host: options.host, fixture: sharedAuditFixture, mock, cacheDir: cacheFor('audit-gap') });
    return { directNew, directHistory, auditGap };
  } finally {
    fs.rmSync(fixtureNew.root, { recursive: true, force: true });
    fs.rmSync(fixtureHistory.root, { recursive: true, force: true });
  }
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  const mock = await startMockServer(options);
  const scratchRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-pi-startup-caches-'));
  const results = {};

  try {
    for (const modelsMode of options.modelsModes) {
      results[modelsMode] = {};
      const sharedAuditFixture = createFixture({ modelsMode, baseUrl: mock.baseUrl, ...options, includeHistory: true });
      try {
        if (options.coldRuns > 0) {
          const coldRuns = [];
          for (let i = 0; i < options.coldRuns; i += 1) {
            const coldCache = path.join(scratchRoot, `cold-${modelsMode}-${i}`);
            fs.mkdirSync(coldCache, { recursive: true });
            coldRuns.push(await executeRun({
              options,
              modelsMode,
              mock,
              cacheDir: { path: coldCache, perScenario: true },
              sharedAuditFixture,
            }));
          }
          results[modelsMode].cold = {
            cacheState: 'empty_per_process',
            summary: summarizeGroup(coldRuns),
            runs: coldRuns,
          };
        }

        if (options.warmRuns > 0) {
          const warmCache = path.join(scratchRoot, `warm-${modelsMode}`);
          fs.mkdirSync(warmCache, { recursive: true });
          // Prime compile cache with one untimed warmup run.
          const warmupFixture = createFixture({ modelsMode, baseUrl: mock.baseUrl, ...options, includeHistory: false });
          try {
            await runDirectNewScenario({ host: options.host, fixture: warmupFixture, mock, cacheDir: warmCache });
          } finally {
            fs.rmSync(warmupFixture.root, { recursive: true, force: true });
          }

          const warmRuns = [];
          for (let i = 0; i < options.warmRuns; i += 1) {
            warmRuns.push(await executeRun({
              options,
              modelsMode,
              mock,
              cacheDir: { path: warmCache, perScenario: false },
              sharedAuditFixture,
            }));
          }
          results[modelsMode].warm = {
            cacheState: 'reused_warm',
            summary: summarizeGroup(warmRuns),
            runs: warmRuns,
          };
        }
      } finally {
        fs.rmSync(sharedAuditFixture.root, { recursive: true, force: true });
      }
    }

    const report = {
      generatedAt: new Date().toISOString(),
      nodeVersion: process.version,
      platform: process.platform,
      arch: process.arch,
      options: {
        coldRuns: options.coldRuns,
        warmRuns: options.warmRuns,
        modelsModes: options.modelsModes,
        modelsDelayMs: options.modelsDelayMs,
        historyDirs: options.historyDirs,
        historyFilesPerDir: options.historyFilesPerDir,
        historyPayloadBytes: options.historyPayloadBytes,
      },
      results,
    };

    const json = `${JSON.stringify(report, null, 2)}\n`;
    if (options.out) {
      fs.mkdirSync(path.dirname(options.out), { recursive: true });
      fs.writeFileSync(options.out, json);
    } else {
      process.stdout.write(json);
    }
  } finally {
    mock.server.closeAllConnections();
    mock.server.close();
    fs.rmSync(scratchRoot, { recursive: true, force: true });
  }
}

await main();

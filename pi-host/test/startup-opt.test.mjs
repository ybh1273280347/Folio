import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import readline from 'node:readline';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';

const HOST = fileURLToPath(new URL('../host.mjs', import.meta.url));

function projectKey(cwd) {
  return fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase();
}

async function startHost({ baseUrl, agentDir, userData, cwd }) {
  const child = spawn(process.execPath, [HOST], {
    env: {
      ...process.env,
      PI_CODING_AGENT_DIR: agentDir,
      FOLIO_USER_DATA: userData,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }),
    },
    windowsHide: true,
  });
  const pending = new Map();
  let seq = 0;
  let stderr = '';
  child.stderr.on('data', chunk => { stderr += chunk; });
  readline.createInterface({ input: child.stdout }).on('line', line => {
    const msg = JSON.parse(line);
    if (msg.type === 'response' && pending.has(msg.requestId)) {
      pending.get(msg.requestId).resolve(msg);
      pending.delete(msg.requestId);
    }
  });
  child.on('exit', code => {
    for (const waiter of pending.values()) waiter.reject(new Error(`Host exited (${code}): ${stderr}`));
  });
  const pKey = projectKey(cwd);
  return {
    send(payload) {
      const requestId = `opt-${++seq}`;
      const deferred = Promise.withResolvers();
      pending.set(requestId, deferred);
      child.stdin.write(`${JSON.stringify({ routeId: 'opt-test', requestId, cwd, projectKey: pKey, ...payload })}\n`);
      return deferred.promise;
    },
    async close() {
      const exited = once(child, 'exit');
      child.stdin.end();
      await exited;
    },
  };
}

test('model discovery coalesces in-flight requests, invalidates on configure, and retries after failure', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-model-cache-test-'));
  const agentDir = path.join(root, 'agent');
  const userData = path.join(root, 'user-data');
  const cwd = path.join(root, 'project');
  fs.mkdirSync(agentDir, { recursive: true });
  fs.mkdirSync(userData, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({
    defaultProvider: 'magpie',
    defaultModel: 'model-v1',
  }));

  let modelsCalls = 0;
  let failNext = true;
  let modelList = [{ id: 'model-v1', name: 'model-v1', object: 'model' }];
  let releaseFetchGate;
  const server = http.createServer(async (req, res) => {
    for await (const _chunk of req) {}
    if (req.url === '/v1/models') {
      modelsCalls += 1;
      if (failNext) {
        failNext = false;
        res.writeHead(503, { 'Content-Type': 'application/json', Connection: 'close' });
        res.end(JSON.stringify({ error: 'temporarily unavailable' }));
        return;
      }
      if (releaseFetchGate) await releaseFetchGate;
      res.writeHead(200, { 'Content-Type': 'application/json', Connection: 'close' });
      res.end(JSON.stringify({ object: 'list', data: modelList }));
      return;
    }
    res.writeHead(404, { Connection: 'close' });
    res.end();
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  const host = await startHost({ baseUrl, agentDir, userData, cwd });

  try {
    // 1. First request fails -> must NOT be cached.
    const c1 = await host.send({ type: 'create_session' });
    const c2 = await host.send({ type: 'create_session' });
    const failedSnap = await host.send({ type: 'snapshot', sessionId: c1.data.sessionId });
    assert.equal(failedSnap.success, false);
    assert.match(failedSnap.error, /HTTP 503/);
    assert.equal(modelsCalls, 1);

    // 2. Two concurrent opens coalesce onto a single /v1/models fetch.
    const gate = Promise.withResolvers();
    releaseFetchGate = gate.promise;
    const p1 = host.send({ type: 'snapshot', sessionId: c1.data.sessionId });
    const p2 = host.send({ type: 'snapshot', sessionId: c2.data.sessionId });
    // Wait briefly so both createRecord calls enter configureModels while the first fetch is in flight.
    setTimeout(() => { releaseFetchGate = undefined; gate.resolve(); }, 80);
    const [s1, s2] = await Promise.all([p1, p2]);
    assert.equal(s1.success, true);
    assert.equal(s2.success, true);
    assert.equal(modelsCalls, 2);

    // 3. A third session reuses the cached model list without another HTTP request.
    const c3 = await host.send({ type: 'create_session' });
    const s3 = await host.send({ type: 'snapshot', sessionId: c3.data.sessionId });
    assert.equal(s3.success, true);
    assert.equal(modelsCalls, 2);

    // 4. configure invalidates cache and refreshes all open sessions via one coalesced request.
    modelList = [{ id: 'model-v2', name: 'model-v2', object: 'model' }];
    const cfg = await host.send({ type: 'configure', settings: { baseUrl, titleModelId: '' } });
    assert.equal(cfg.success, true);
    assert.equal(modelsCalls, 3);
    const avail = await host.send({ type: 'get_available_models', sessionId: c1.data.sessionId });
    assert.equal(avail.success, true);
    assert.ok(avail.data.models.some(m => m.provider === 'magpie' && m.id === 'model-v2'));
    assert.ok(!avail.data.models.some(m => m.provider === 'magpie' && m.id === 'model-v1'));

    // 5. Creating models.json immediately overrides cached HTTP discovery on next session.
    fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({
      providers: {
        magpie: {
          baseUrl: `${baseUrl}/v1`,
          api: 'openai-completions',
          apiKey: 'local-key',
          models: [{
            id: 'local-json-model',
            name: 'local-json-model',
            reasoning: false,
            input: ['text'],
            contextWindow: 100000,
            maxTokens: 8192,
            cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
          }],
        },
      },
    }));
    const c4 = await host.send({ type: 'create_session' });
    const s4 = await host.send({ type: 'snapshot', sessionId: c4.data.sessionId });
    assert.equal(s4.success, true);
    assert.equal(modelsCalls, 3);
    const avail4 = await host.send({ type: 'get_available_models', sessionId: c4.data.sessionId });
    assert.ok(avail4.data.models.some(m => m.provider === 'magpie' && m.id === 'local-json-model'));
  } finally {
    await host.close();
    server.closeAllConnections();
    server.close();
    fs.rmSync(root, { recursive: true, force: true });
  }
});

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';

const HOST = fileURLToPath(new URL('../host.mjs', import.meta.url));
const PROFILE_PREFIX = '[pi-startup-profile] ';

async function runSimpleSession(enableProfile) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-profile-test-'));
  const agentDir = path.join(root, 'agent');
  const userData = path.join(root, 'user-data');
  const cwd = path.join(root, 'project');
  fs.mkdirSync(agentDir, { recursive: true });
  fs.mkdirSync(userData, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({
    providers: {
      magpie: {
        baseUrl: 'http://127.0.0.1:9/v1',
        api: 'openai-completions',
        apiKey: 'secret-token-must-not-appear',
        models: [{
          id: 'test-model',
          name: 'test-model',
          reasoning: false,
          input: ['text'],
          contextWindow: 10000,
          maxTokens: 100,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
        }],
      },
    },
  }));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({
    defaultProvider: 'magpie',
    defaultModel: 'test-model',
  }));

  const env = {
    ...process.env,
    PI_CODING_AGENT_DIR: agentDir,
    FOLIO_USER_DATA: userData,
    FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl: 'http://127.0.0.1:9', titleModelId: '' }),
  };
  if (enableProfile) env.FOLIO_PI_STARTUP_PROFILE = '1';
  else delete env.FOLIO_PI_STARTUP_PROFILE;

  const child = spawn(process.execPath, [HOST], { env, windowsHide: true });
  const stdoutLines = [];
  const stderrLines = [];
  const pending = new Map();

  readline.createInterface({ input: child.stdout }).on('line', line => {
    stdoutLines.push(line);
    const msg = JSON.parse(line);
    if (msg.type === 'response' && pending.has(msg.requestId)) {
      pending.get(msg.requestId).resolve(msg);
      pending.delete(msg.requestId);
    }
  });
  readline.createInterface({ input: child.stderr }).on('line', line => stderrLines.push(line));

  const projectKey = fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase();
  const send = (requestId, payload) => {
    const deferred = Promise.withResolvers();
    pending.set(requestId, deferred);
    child.stdin.write(`${JSON.stringify({ routeId: 't', requestId, cwd, projectKey, ...payload })}\n`);
    return deferred.promise;
  };

  try {
    const created = await send('r1', { type: 'create_session' });
    assert.equal(created.success, true);
    const snapshot = await send('r2', { type: 'snapshot', sessionId: created.data.sessionId });
    assert.equal(snapshot.success, true);
    const exited = once(child, 'exit');
    child.stdin.end();
    const [code] = await exited;
    assert.equal(code, 0);
    return { stdoutLines, stderrLines, root, agentDir, userData, cwd };
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

test('startup profile stays silent by default and keeps stdout pure when enabled', async () => {
  const normal = await runSimpleSession(false);
  assert.equal(normal.stderrLines.some(line => line.startsWith(PROFILE_PREFIX)), false);
  for (const line of normal.stdoutLines) assert.doesNotThrow(() => JSON.parse(line));

  const profiled = await runSimpleSession(true);
  for (const line of profiled.stdoutLines) {
    assert.equal(line.includes(PROFILE_PREFIX), false);
    assert.doesNotThrow(() => JSON.parse(line));
  }
  const records = profiled.stderrLines
    .filter(line => line.startsWith(PROFILE_PREFIX))
    .map(line => ({ raw: line, data: JSON.parse(line.slice(PROFILE_PREFIX.length)) }));
  assert.ok(records.some(r => r.data.type === 'meta' && r.data.nodeVersion && r.data.piVersion));
  assert.ok(records.some(r => r.data.type === 'parallel' && r.data.name === 'runtime_imports' && Array.isArray(r.data.items)));
  assert.ok(records.some(r => r.data.type === 'span' && r.data.name === 'create_record'));
  assert.ok(records.some(r => r.data.type === 'resources' && r.data.phase === 'after_create_record'));
  for (const r of records) {
    assert.equal(r.raw.includes('secret-token-must-not-appear'), false);
    assert.equal(r.raw.includes(profiled.root), false);
    assert.equal(r.raw.includes(profiled.cwd), false);
    assert.equal(r.raw.includes(profiled.agentDir), false);
  }
});

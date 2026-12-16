import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  PartialStreamLog,
  partialLogPath,
  readInterruptedPartialSnapshot,
  replayPartialLog,
  replaceFileSync,
  restoreInterruptedPartial,
} from '../sessions/partial-log.mjs';

test('PartialStreamLog uses one open fd without renameSync and skips toolcall deltas', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-partial-log-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const sessionFile = path.join(dir, 'session.jsonl');

  let openCount = 0;
  let renameCount = 0;
  let writeCount = 0;
  const spyFs = {
    openSync(...args) { openCount += 1; return fs.openSync(...args); },
    writeSync(...args) { writeCount += 1; return fs.writeSync(...args); },
    closeSync(...args) { return fs.closeSync(...args); },
    rmSync(...args) { return fs.rmSync(...args); },
    renameSync() { renameCount += 1; throw new Error('renameSync must not be called'); },
  };

  const log = new PartialStreamLog({ fsImpl: spyFs });
  const partial = { role: 'assistant', content: [{ type: 'thinking', thinking: '先分析' }] };

  log.record(sessionFile, 'leaf-1', { type: 'start' }, { role: 'assistant', content: [] });
  assert.equal(openCount, 0);

  log.record(sessionFile, 'leaf-1', { type: 'thinking_delta', contentIndex: 0, delta: '先分析' }, partial);
  assert.equal(openCount, 1);
  assert.equal(writeCount, 1);

  partial.content[0].thinking += '再修改';
  log.record(sessionFile, 'leaf-1', { type: 'thinking_delta', contentIndex: 0, delta: '再修改' }, partial);
  assert.equal(openCount, 1);
  assert.equal(writeCount, 2);

  // Huge toolcall deltas must produce zero disk I/O and keep index alignment for subsequent text.
  partial.content.push({ type: 'toolCall', id: 'tc-1', name: 'edit', arguments: { path: 'a.md', oldText: 'x'.repeat(2000) } });
  const writesBeforeTool = writeCount;
  log.record(sessionFile, 'leaf-1', { type: 'toolcall_start', contentIndex: 1 }, partial);
  log.record(sessionFile, 'leaf-1', { type: 'toolcall_delta', contentIndex: 1, delta: '{"oldText":"..."}' }, partial);
  log.record(sessionFile, 'leaf-1', { type: 'toolcall_end', contentIndex: 1 }, partial);
  assert.equal(writeCount, writesBeforeTool);

  partial.content.push({ type: 'text', text: '已经定位' });
  log.record(sessionFile, 'leaf-1', { type: 'text_delta', contentIndex: 2, delta: '已经定位' }, partial);
  partial.content[2].text += '并修复。';
  log.record(sessionFile, 'leaf-1', { type: 'text_delta', contentIndex: 2, delta: '并修复。' }, partial);
  log.close();

  assert.equal(openCount, 1);
  assert.equal(renameCount, 0);

  const appended = [];
  restoreInterruptedPartial({
    getSessionFile: () => sessionFile,
    getLeafId: () => 'leaf-1',
    appendMessage: message => appended.push(message),
  });

  assert.equal(appended.length, 1);
  assert.equal(appended[0].stopReason, 'aborted');
  assert.deepEqual(appended[0].content, [
    { type: 'thinking', thinking: '先分析再修改' },
    { type: 'text', text: '已经定位并修复。' },
  ]);
  assert.equal(fs.existsSync(partialLogPath(sessionFile)), false);
});

test('replayPartialLog ignores truncated trailing lines and supersedes prior turn snapshots', () => {
  const raw = [
    JSON.stringify({ type: 'snapshot', parentId: 'old-leaf', partial: { role: 'assistant', content: [{ type: 'text', text: '旧轮次' }] } }),
    JSON.stringify({ type: 'delta', index: 0, kind: 'text', delta: '残留' }),
    JSON.stringify({ type: 'snapshot', parentId: 'new-leaf', partial: { role: 'assistant', content: [{ type: 'text', text: '新轮次' }] } }),
    JSON.stringify({ type: 'delta', index: 0, kind: 'text', delta: '继续输出' }),
    '{"type":"delta","index":0,"kind":"text","delta":"半截未写完',
  ].join('\n');

  const snapshot = replayPartialLog(raw);
  assert.equal(snapshot.parentId, 'new-leaf');
  assert.deepEqual(snapshot.partial.content, [{ type: 'text', text: '新轮次继续输出' }]);
});

test('restoreInterruptedPartial migrates legacy .partial.json.tmp and cleans all partial files', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-partial-legacy-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const sessionFile = path.join(dir, 'session.jsonl');
  const legacyFile = `${sessionFile}.partial.json`;
  fs.writeFileSync(legacyFile, JSON.stringify({
    parentId: 'leaf-legacy',
    partial: { role: 'assistant', content: [{ type: 'text', text: '旧格式快照' }] },
  }));
  fs.writeFileSync(`${legacyFile}.tmp`, JSON.stringify({
    parentId: 'leaf-legacy',
    partial: { role: 'assistant', content: [{ type: 'text', text: '旧格式临时快照' }] },
  }));

  const appended = [];
  restoreInterruptedPartial({
    getSessionFile: () => sessionFile,
    getLeafId: () => 'leaf-legacy',
    appendMessage: message => appended.push(message),
  });

  assert.equal(appended.length, 1);
  assert.equal(appended[0].content[0].text, '旧格式临时快照');
  assert.equal(fs.existsSync(legacyFile), false);
  assert.equal(fs.existsSync(`${legacyFile}.tmp`), false);
});

test('PartialStreamLog isolates write failures per turn and recovers on the next turn', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-partial-fault-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const sessionFile = path.join(dir, 'session.jsonl');

  let failWrites = true;
  const errors = [];
  const flakyFs = {
    openSync(...args) { return fs.openSync(...args); },
    writeSync(...args) {
      if (failWrites) {
        const error = new Error('EPERM: simulated write failure');
        error.code = 'EPERM';
        throw error;
      }
      return fs.writeSync(...args);
    },
    closeSync(...args) { return fs.closeSync(...args); },
    rmSync(...args) { return fs.rmSync(...args); },
  };

  const log = new PartialStreamLog({ fsImpl: flakyFs, logError: message => errors.push(message), sleep: () => {} });
  const partial1 = { role: 'assistant', content: [{ type: 'text', text: '第一段' }] };
  assert.doesNotThrow(() => {
    log.record(sessionFile, 'leaf-1', { type: 'text_delta', contentIndex: 0, delta: '第一段' }, partial1);
    log.record(sessionFile, 'leaf-1', { type: 'text_delta', contentIndex: 0, delta: '第二段' }, partial1);
  });
  assert.equal(errors.length, 1);

  failWrites = false;
  const partial2 = { role: 'assistant', content: [{ type: 'text', text: '下一轮正常写入' }] };
  log.record(sessionFile, 'leaf-2', { type: 'text_delta', contentIndex: 0, delta: '下一轮正常写入' }, partial2);
  log.close();

  const snapshot = readInterruptedPartialSnapshot(sessionFile);
  assert.equal(snapshot.parentId, 'leaf-2');
  assert.equal(snapshot.partial.content[0].text, '下一轮正常写入');
});

test('replaceFileSync retries transient Windows lock errors and rethrows permanent failures', () => {
  let renameAttempts = 0;
  const sleeps = [];
  replaceFileSync('a.tmp', 'a.json', {
    attempts: 4,
    baseDelayMs: 5,
    sleep: ms => sleeps.push(ms),
    fsImpl: {
      renameSync() {
        renameAttempts += 1;
        if (renameAttempts < 3) {
          const error = new Error('EPERM: locked');
          error.code = 'EPERM';
          throw error;
        }
      },
    },
  });
  assert.equal(renameAttempts, 3);
  assert.deepEqual(sleeps, [5, 10]);

  assert.throws(() => replaceFileSync('a.tmp', 'a.json', {
    attempts: 3,
    sleep: () => {},
    fsImpl: {
      renameSync() {
        const error = new Error('ENOENT: missing');
        error.code = 'ENOENT';
        throw error;
      },
    },
  }), { code: 'ENOENT' });
});

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { loadPiSdk } from '../sessions/pi-sdk.mjs';
import { nativeLocalTools } from '../tools/workspace/native-local-tools.mjs';
import { WorkspaceToolBridge } from '../tools/workspace/bridge.mjs';

async function makeTempProject(t) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'folio-native-tools-'));
  t.after(async () => {
    await fs.rm(dir, { recursive: true, force: true });
  });
  return dir;
}

test('nativeLocalTools exposes the 4 batch tools without run_checks or apply_edits.verify', () => {
  const tools = nativeLocalTools(async () => ({ status: 'ok', text: '', isError: false }), { cwd: process.cwd() });
  assert.deepEqual(
    tools.map(item => item.name),
    ['batch_search', 'quick_outline', 'read_slices', 'apply_edits'],
  );
  const editTool = tools.find(item => item.name === 'apply_edits');
  assert.equal(editTool.parameters.properties.verify, undefined);
});

test('native batch_search forwards requests, results, and cancellations over WorkspaceToolBridge', async () => {
  const sent = [];
  const bridge = new WorkspaceToolBridge(msg => sent.push(msg), 'native_local', { timeoutMs: 5000 });
  const owner = { projectKey: 'c:\\project', sessionId: 'session-1' };
  const [searchTool] = nativeLocalTools((op, params, signal) => bridge.request(owner, op, params, signal), { cwd: 'c:\\project' });

  const queryParams = { queries: [{ type: 'text', pattern: '红黑树', fileType: 'md' }] };
  const pending = searchTool.execute('call-1', queryParams);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].type, 'workspace_tool_request');
  assert.equal(sent[0].channel, 'native_local');
  assert.equal(sent[0].operation, 'batch_search');
  assert.deepEqual(sent[0].params, queryParams);

  bridge.respond({
    ...owner,
    id: sent[0].id,
    result: { status: 'ok', text: '## Query 1 [text] 红黑树\nnotes/tree.md:1:红黑树', isError: false, details: { queryCount: 1 } },
  });
  const res = await pending;
  assert.equal(res.isError, false);
  assert.match(res.content[0].text, /notes\/tree\.md:1:红黑树/);
  assert.deepEqual(res.details, { queryCount: 1 });

  const abort = new AbortController();
  const cancelling = searchTool.execute('call-2', queryParams, abort.signal);
  const reqId = sent[1].id;
  abort.abort();
  const cancelRes = await cancelling;
  assert.equal(cancelRes.isError, true);
  assert.deepEqual(cancelRes.details, { cancelled: true });
  assert.equal(sent[2].type, 'workspace_tool_cancel');
  assert.equal(sent[2].channel, 'native_local');
  assert.equal(sent[2].id, reqId);
});

test('native quick_outline and read_slices forward requests over WorkspaceToolBridge', async () => {
  const sent = [];
  const bridge = new WorkspaceToolBridge(msg => sent.push(msg), 'native_local', { timeoutMs: 5000 });
  const owner = { projectKey: 'c:\\project', sessionId: 'session-1' };
  const tools = nativeLocalTools((op, params, signal) => bridge.request(owner, op, params, signal), { cwd: 'c:\\project' });
  const outlineTool = tools.find(t => t.name === 'quick_outline');
  const sliceTool = tools.find(t => t.name === 'read_slices');

  const p1 = outlineTool.execute('call-o', { paths: ['doc.md', 'paper.tex'] });
  assert.equal(sent[0].operation, 'quick_outline');
  assert.deepEqual(sent[0].params, { paths: ['doc.md', 'paper.tex'] });
  bridge.respond({
    ...owner,
    id: sent[0].id,
    result: { status: 'ok', text: '## Outline: doc.md (11 lines)\nL1-L4 [frontmatter]', isError: false, details: { fileCount: 2 } },
  });
  const r1 = await p1;
  assert.equal(r1.isError, false);
  assert.match(r1.content[0].text, /L1-L4 \[frontmatter\]/);

  const p2 = sliceTool.execute('call-s', { outlines: ['doc.md'], lineRanges: ['paper.tex:4-7'] });
  assert.equal(sent[1].operation, 'read_slices');
  bridge.respond({
    ...owner,
    id: sent[1].id,
    result: { status: 'ok', text: '## Outline: doc.md\n## Slice: paper.tex:4-7', isError: false, details: { outlineCount: 1, sliceCount: 1 } },
  });
  const r2 = await p2;
  assert.equal(r2.isError, false);
  assert.deepEqual(r2.details, { outlineCount: 1, sliceCount: 1 });
});

test('native apply_edits shares Pi withFileMutationQueue with built-in edit/write and preserves rollbackFailures', async t => {
  const cwd = await makeTempProject(t);
  await fs.mkdir(path.join(cwd, 'real'));
  await fs.symlink(path.join(cwd, 'real'), path.join(cwd, 'alias'), 'junction');
  const filePath = path.join(cwd, 'real', 'shared.md');
  await fs.writeFile(filePath, 'hello\n', 'utf8');

  const sent = [];
  const dispatched = Promise.withResolvers();
  const bridge = new WorkspaceToolBridge(msg => {
    sent.push(msg);
    dispatched.resolve();
  }, 'native_local', { timeoutMs: 5000 });
  const owner = { projectKey: cwd.toLowerCase(), sessionId: 'session-1' };
  const tools = nativeLocalTools((op, params, signal) => bridge.request(owner, op, params, signal), { cwd });
  const editTool = tools.find(tool => tool.name === 'apply_edits');

  const order = [];
  const controller = new AbortController();
  const pendingEdit = editTool.execute('call-edit', {
    edits: [
      { path: 'real/shared.md', hunks: [{ target: 'hel', replacement: 'wor' }] },
      { path: 'alias/shared.md', hunks: [{ target: 'lo', replacement: 'ld' }] },
    ],
  }, controller.signal);

  // Wait until apply_edits has acquired the mutation queue and sent its RPC request.
  await dispatched.promise;
  assert.equal(sent[0].operation, 'apply_edits');
  controller.abort();
  assert.equal(sent[1].type, 'workspace_tool_cancel');

  // A concurrent built-in edit/write using Pi's bundled withFileMutationQueue on the same file must wait!
  const { withFileMutationQueue } = await loadPiSdk();
  const concurrentBuiltIn = withFileMutationQueue(filePath, async () => {
    order.push('builtin_entered');
  });
  // Pi serializes queue registration. An independent file can enter after the blocked one registers.
  await withFileMutationQueue(path.join(cwd, 'other.md'), async () => {});
  assert.deepEqual(order, [], 'built-in edit/write must wait while native apply_edits is in flight');

  order.push('rpc_responding');
  bridge.respond({
    ...owner,
    id: sent[0].id,
    result: {
      status: 'ok',
      text: 'Write failed: shared.md: external change. Rollback incomplete: shared.md: File changed',
      isError: true,
      details: {
        files: [],
        rollbackFailures: ['shared.md: File changed'],
        summary: { written: 0, created: 0, unchanged: 0, failed: 1, dryRun: false },
      },
    },
  });

  const editRes = await pendingEdit;
  await concurrentBuiltIn;
  assert.equal(editRes.isError, true);
  assert.deepEqual(editRes.details.files, []);
  assert.deepEqual(editRes.details.rollbackFailures, ['shared.md: File changed']);
  assert.deepEqual(order, ['rpc_responding', 'builtin_entered']);
});

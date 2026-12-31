import { test } from 'node:test';
import assert from 'node:assert/strict';
import { historyTools } from '../tools/workspace/history-tools.mjs';

test('history tools expose the 6 git-like verbs and forward read operations', async t => {
  const request = t.mock.fn(async (op, params) => {
    if (op === 'log') return { status: 'ok', mode: 'file_timeline', path: params.path, revisions: [] };
    if (op === 'show') return { status: 'ok', mode: 'file', path: params.path, rev: params.rev, text: 'hello' };
    if (op === 'diff') return { status: 'ok', mode: 'file_diff', path: params.path, added_lines: 1, removed_lines: 0 };
    if (op === 'search') return { status: 'ok', query: params.query, matches: [] };
    return { status: 'ok' };
  });
  const confirm = t.mock.fn(async () => true);

  const tools = historyTools(request, confirm);
  assert.deepEqual(
    tools.map(tool => tool.name),
    [
      'folio_history_log',
      'folio_history_show',
      'folio_history_diff',
      'folio_history_search',
      'folio_history_checkpoint',
      'folio_history_restore',
    ],
  );

  const logRes = await tools[0].execute('c1', { path: 'notes/a.md' });
  assert.equal(logRes.isError, false);
  assert.equal(request.mock.calls[0].arguments[0], 'log');

  const showRes = await tools[1].execute('c2', { path: 'notes/a.md', rev: 'HEAD~1', start_line: 1, end_line: 50 });
  assert.equal(showRes.isError, false);
  assert.equal(request.mock.calls[1].arguments[0], 'show');

  const diffRes = await tools[2].execute('c3', { path: 'notes/a.md' });
  assert.equal(diffRes.isError, false);
  assert.equal(request.mock.calls[2].arguments[0], 'diff');

  const searchRes = await tools[3].execute('c4', { query: 'foo', regex: true });
  assert.equal(searchRes.isError, false);
  assert.equal(request.mock.calls[3].arguments[0], 'search');
  assert.equal(confirm.mock.callCount(), 0);
});

test('checkpoint delete confirms only when pinned and skips confirmation when unpinned', async t => {
  let isPinned = true;
  const request = t.mock.fn(async (op, params) => {
    assert.equal(op, 'checkpoint');
    if (params.action === 'get') {
      return { status: 'ok', action: 'get', name: params.name_or_id, note: '重要版本', pinned: isPinned, file_count: 2 };
    }
    return { status: 'ok', action: 'delete', deleted: true, name: params.name_or_id };
  });
  let allow = false;
  const confirm = t.mock.fn(async () => allow);
  const checkpointTool = historyTools(request, confirm).find(x => x.name === 'folio_history_checkpoint');

  // Pinned + declined -> cancelled without delete RPC
  const declined = await checkpointTool.execute('c1', { action: 'delete', name_or_id: 'v1' });
  assert.equal(declined.isError, true);
  assert.equal(confirm.mock.callCount(), 1);
  assert.equal(request.mock.callCount(), 1);

  // Pinned + approved -> deletes
  allow = true;
  const approved = await checkpointTool.execute('c2', { action: 'delete', name_or_id: 'v1' });
  assert.equal(approved.isError, false);
  assert.equal(confirm.mock.callCount(), 2);
  assert.equal(request.mock.calls[2].arguments[1].action, 'delete');

  // Unpinned -> deletes directly without confirmation
  isPinned = false;
  const unpinned = await checkpointTool.execute('c3', { action: 'delete', name_or_id: 'temp' });
  assert.equal(unpinned.isError, false);
  assert.equal(confirm.mock.callCount(), 2);
});

test('restore runs dry_run preflight, confirms with summary, and forwards expected_revisions', async t => {
  const calls = [];
  const request = t.mock.fn(async (op, params) => {
    calls.push({ op, params });
    if (params.dry_run) {
      return {
        status: 'ok',
        dry_run: true,
        ready_count: 1,
        restored_count: 0,
        already_matches_count: 0,
        blocked_count: 0,
        files: [{
          path: 'notes/a.md',
          action: 'restore',
          target_ref: 'HEAD~1 (entry:5)',
          status: 'ready',
          current_revision: 'abc123',
          added_lines: 3,
          removed_lines: 1,
          hunks: 1,
        }],
      };
    }
    return { status: 'ok', dry_run: false, restored_count: 1, files: [{ path: 'notes/a.md', status: 'restored' }] };
  });

  const confirm = t.mock.fn(async (title, message, opts) => {
    assert.match(title, /notes\/a\.md/);
    assert.match(message, /\+3 \/ -1/);
    assert.equal(opts?.historyApproval, true);
    return true;
  });

  const restoreTool = historyTools(request, confirm).find(x => x.name === 'folio_history_restore');
  assert.equal(restoreTool.executionMode, 'sequential');

  // dry_run skips confirm
  const dry = await restoreTool.execute('c1', { files: [{ path: 'notes/a.md', rev: 'HEAD~1' }], dry_run: true });
  assert.equal(dry.isError, false);
  assert.equal(confirm.mock.callCount(), 0);
  assert.equal(calls.length, 1);

  // Real restore preflights, confirms, then commits with expected_revisions
  const committed = await restoreTool.execute('c2', { files: [{ path: 'notes/a.md', rev: 'HEAD~1' }] });
  assert.equal(committed.isError, false);
  assert.equal(confirm.mock.callCount(), 1);
  assert.equal(calls.length, 3);
  assert.equal(calls[2].params.dry_run, false);
  assert.deepEqual(calls[2].params.expected_revisions, { 'notes/a.md': 'abc123' });
});

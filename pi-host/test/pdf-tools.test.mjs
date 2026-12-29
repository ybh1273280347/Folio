import { test } from 'node:test';
import assert from 'node:assert/strict';
import { pdfTools } from '../tools/workspace/pdf-tools.mjs';
import { WorkspaceToolBridge } from '../tools/workspace/bridge.mjs';

test('pdf tool replies stay isolated to their originating session', async () => {
  const sent = [];
  const bridge = new WorkspaceToolBridge(event => sent.push(event), 'pdf');
  const a = { projectKey: 'project-a', sessionId: 'a' };
  const b = { projectKey: 'project-b', sessionId: 'b' };
  const first = bridge.request(a, 'info', { path: 'paper.pdf' });
  const second = bridge.request(b, 'merge', { paths: ['a.pdf', 'b.pdf'], output_path: 'out.pdf' });
  assert.throws(() => bridge.respond({ ...b, id: sent[0].id, result: { status: 'ok' } }), /归属/);
  bridge.respond({ ...b, id: sent[1].id, result: { status: 'ok', output_path: 'out.pdf', page_count: 5 } });
  bridge.respond({ ...a, id: sent[0].id, result: { status: 'ok', page_count: 12 } });
  assert.deepEqual(await first, { status: 'ok', page_count: 12 });
  assert.deepEqual(await second, { status: 'ok', output_path: 'out.pdf', page_count: 5 });
});

test('cancelling a pdf tool notifies Folio and settles as cancelled', async () => {
  const sent = [];
  const bridge = new WorkspaceToolBridge(event => sent.push(event), 'pdf');
  const signal = new AbortController();
  const owner = { projectKey: 'project', sessionId: 'session' };
  const result = bridge.request(owner, 'split', { path: 'book.pdf', mode: 'every', every: 10 }, signal.signal);
  signal.abort();
  assert.deepEqual(sent[1], {
    ...owner, type: 'workspace_tool_cancel', channel: 'pdf', id: sent[0].id,
  });
  bridge.respond({ ...owner, id: sent[0].id, result: { status: 'ok' } });
  assert.equal((await result).status, 'cancelled');
});

test('pdfTools registers all expected PDF tools and forwards operations', async () => {
  const calls = [];
  const tools = pdfTools(async (operation, params) => {
    calls.push({ operation, params });
    return { status: 'ok', operation };
  });
  assert.deepEqual(
    tools.map(t => t.name),
    [
      'folio_pdf_info',
      'folio_pdf_metadata_update',
      'folio_pdf_merge',
      'folio_pdf_split',
      'folio_pdf_edit_pages',
      'folio_pdf_security',
      'folio_pdf_export_annotations',
    ],
  );
  const res = await tools[2].execute('call-1', { paths: ['a.pdf', 'b.pdf'], output_path: 'merged.pdf' });
  assert.equal(res.isError, false);
  assert.equal(calls[0].operation, 'merge');
  const annRes = await tools[6].execute('call-2', { path: 'paper.pdf' });
  assert.equal(annRes.isError, false);
  assert.equal(calls[1].operation, 'export_annotations');
});

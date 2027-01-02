import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Value } from '@sinclair/typebox/value';
import { databaseTools } from '../tools/workspace/database-tools.mjs';

test('databaseTools registers all 5 tools and forwards validated operations', async () => {
  const calls = [];
  const request = async (operation, params) => {
    calls.push({ operation, params });
    if (params?.simulateError) {
      return {
        status: 'error',
        error: { code: 'invalid_path', message: 'bad path', retryable: false },
      };
    }
    return { status: 'ok', operation };
  };

  const tools = databaseTools(request);
  assert.deepEqual(
    tools.map(t => t.name),
    [
      'folio_database_query',
      'folio_database_get_properties',
      'folio_database_set_properties',
      'folio_database_create_base',
      'folio_database_update_base_files',
    ],
  );

  const queryTool = tools.find(t => t.name === 'folio_database_query');
  const queryParams = {
    base_path: '文献管理.base',
    filters: [{ column: 'status', op: 'is', value: '阅读中' }],
    sorts: [{ column: 'year', descending: true }],
    limit: 50,
  };
  assert.ok(Value.Check(queryTool.parameters, queryParams));
  const queryRes = await queryTool.execute('q1', queryParams);
  assert.equal(queryRes.isError, false);
  assert.equal(calls[0].operation, 'query');
  assert.equal(calls[0].params.base_path, '文献管理.base');

  const getTool = tools.find(t => t.name === 'folio_database_get_properties');
  const getParams = { paths: ['papers/attention.md', 'papers/deepseek.pdf'] };
  assert.ok(Value.Check(getTool.parameters, getParams));
  const getRes = await getTool.execute('g1', getParams);
  assert.equal(getRes.isError, false);
  assert.equal(calls[1].operation, 'get_properties');

  const setTool = tools.find(t => t.name === 'folio_database_set_properties');
  const setParams = {
    updates: [{
      path: 'papers/attention.md',
      set: { status: '已读', year: 2017, done: true },
      remove: ['draft'],
      tags: ['Transformer'],
    }],
  };
  assert.ok(Value.Check(setTool.parameters, setParams));
  const setRes = await setTool.execute('s1', setParams);
  assert.equal(setRes.isError, false);
  assert.equal(calls[2].operation, 'set_properties');
  assert.equal(calls[2].params.updates[0].set.status, '已读');

  const createTool = tools.find(t => t.name === 'folio_database_create_base');
  const createParams = {
    path: 'papers/reading.base',
    source: {
      mode: 'manual',
      files: ['papers/attention.md', 'drafts/main.tex'],
    },
    properties: [{
      key: 'status',
      ty: 'select',
      options: [{ value: '待读', color: 0 }, { value: '已读', color: 2 }],
    }],
    views: [
      { id: 'table', name: '表格' },
      { id: 'board', name: '看板', kind: 'board', group_by: 'status', card_fields: ['$tags'] },
    ],
    overwrite: false,
  };
  assert.ok(Value.Check(createTool.parameters, createParams));
  const createRes = await createTool.execute('c1', createParams);
  assert.equal(createRes.isError, false);
  assert.equal(calls[3].operation, 'create_base');

  const updateFilesTool = tools.find(t => t.name === 'folio_database_update_base_files');
  const updateFilesParams = {
    path: 'papers/reading.base',
    add_files: ['papers/deepseek.pdf'],
    remove_files: ['drafts/main.tex'],
  };
  assert.ok(Value.Check(updateFilesTool.parameters, updateFilesParams));
  const updateFilesRes = await updateFilesTool.execute('u1', updateFilesParams);
  assert.equal(updateFilesRes.isError, false);
  assert.equal(calls[4].operation, 'update_base_files');

  const errRes = await queryTool.execute('q-err', { simulateError: true });
  assert.equal(errRes.isError, true);
});

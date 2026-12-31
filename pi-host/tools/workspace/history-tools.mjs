/** Git-like local version history tools bridged to Folio Workspace (`folio_history_*`). */
import path from 'node:path';
import { realpath } from 'node:fs/promises';
import { Type } from '@sinclair/typebox';
import { loadPiSdk } from '../../sessions/pi-sdk.mjs';
import { toolResult } from '../tool-result.mjs';
import { cancelled } from './bridge.mjs';

const relPath = Type.String({
  minLength: 1,
  description: '项目内文件相对路径，使用正斜杠（如 notes/plan.md）。',
});
const revSpec = Type.String({
  minLength: 1,
  description: '版本引用：WORKTREE（当前磁盘）、DRAFT（编辑器未保存草稿）、HEAD、HEAD~N、entry:<id>、batch:<id>、cp:<名称> 或 7–64 位哈希前缀。',
});
const timeBound = Type.Union([
  Type.Integer({ description: 'Unix 秒级时间戳' }),
  Type.String({ minLength: 1, description: 'ISO-8601 日期或时间（如 2026-12-31 或 2026-12-31T10:00:00+08:00）' }),
]);
const sourceKind = Type.Union([
  Type.Literal('auto'),
  Type.Literal('save'),
  Type.Literal('restore'),
  Type.Literal('external'),
  Type.Literal('agent'),
]);
const cursorType = Type.Union([Type.Integer(), Type.String({ minLength: 1 })]);
const schema = fields => Type.Object(fields, { additionalProperties: false });

let mutationQueuePromise;
function getWithFileMutationQueue() {
  mutationQueuePromise ??= loadPiSdk().then(mod => mod.withFileMutationQueue);
  return mutationQueuePromise;
}

async function collectMutationQueuePaths(cwd, relPaths) {
  if (!cwd || !Array.isArray(relPaths) || relPaths.length === 0) return [];
  const seen = new Map();
  for (const rel of relPaths) {
    if (typeof rel !== 'string' || !rel.trim()) continue;
    let resolved = path.resolve(cwd, rel.trim());
    try {
      resolved = await realpath(resolved);
    } catch (error) {
      if (error.code !== 'ENOENT' && error.code !== 'ENOTDIR') throw error;
    }
    const key = process.platform === 'win32' ? resolved.toLowerCase() : resolved;
    if (!seen.has(key)) seen.set(key, resolved);
  }
  return [...seen.entries()]
    .sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0))
    .map(([, absPath]) => absPath);
}

async function runInMutationQueue(paths, fn) {
  if (!paths.length) return fn();
  const withFileMutationQueue = await getWithFileMutationQueue();
  const step = index => (
    index >= paths.length
      ? fn()
      : withFileMutationQueue(paths[index], () => step(index + 1))
  );
  return step(0);
}

function formatRestoreAction(file) {
  if (file.action === 'trash_created') return '移入废纸篓（撤回新建）';
  if (file.action === 'recreate') return `重建已删文件 → ${file.target_ref}`;
  return `恢复 → ${file.target_ref}`;
}

function buildRestoreConfirmMessage(preview) {
  const ready = (preview.files ?? []).filter(f => f.status === 'ready');
  const blocked = (preview.files ?? []).filter(f => f.status === 'blocked');
  const lines = ready.slice(0, 15).map(file => {
    const stat = file.action === 'trash_created'
      ? `-${file.removed_lines ?? 0} 行`
      : `+${file.added_lines ?? 0} / -${file.removed_lines ?? 0} 行`;
    return `• ${file.path}：${formatRestoreAction(file)}（${stat}）`;
  });
  if (ready.length > 15) {
    lines.push(`… 另有 ${ready.length - 15} 个文件`);
  }
  if (blocked.length > 0) {
    lines.push('', `以下 ${blocked.length} 个文件被安全护栏跳过：`);
    for (const file of blocked.slice(0, 5)) {
      lines.push(`• ${file.path}：${file.reason ?? '已阻止'}`);
    }
    if (blocked.length > 5) lines.push(`… 另有 ${blocked.length - 5} 项`);
  }
  lines.push('', '恢复前的内容会自动记录到本地历史，仍可再次回退。');
  return lines.join('\n');
}

export function historyTools(request, confirm, record) {
  const cwd = record?.cwd;
  const call = operation => async (_id, params, signal) =>
    toolResult(await request(operation, params ?? {}, signal));

  return [
    {
      name: 'folio_history_log',
      label: '查看本地历史日志',
      description: '类似 git log：查看当前 Folio 空间的本地版本历史（不依赖 .git）。传 path 时返回该文件去重后的版本时间线（含 HEAD/HEAD~N 偏移、命中的里程碑与当前工作区状态）；不传 path 时按批次分页列出全空间或目录内的改动；传 turns_only: true 或 session: "current" 可查看 AI 对话修改轮次。',
      promptSnippet: 'Inspect Folio local version history timeline, space-wide change batches, or AI edit turns (git log equivalent)',
      parameters: schema({
        path: Type.Optional(relPath),
        path_prefix: Type.Optional(Type.String({ minLength: 1, description: '按目录前缀筛选（如 notes/chapters）。' })),
        sources: Type.Optional(Type.Array(sourceKind, { minItems: 1, maxItems: 5 })),
        session: Type.Optional(Type.String({ minLength: 1, description: '按 AI 会话过滤，传 "current" 表示当前对话。' })),
        turns_only: Type.Optional(Type.Boolean({ description: '仅列出 AI 修改轮次，默认 false。' })),
        since: Type.Optional(timeBound),
        until: Type.Optional(timeBound),
        limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 100, description: '默认 20 条。' })),
        cursor: Type.Optional(cursorType),
      }),
      execute: call('log'),
    },
    {
      name: 'folio_history_show',
      label: '查看历史快照或批次详情',
      description: '类似 git show：传 path + rev 读取指定历史版本的文件行切片（支持 WORKTREE/DRAFT/HEAD/HEAD~N/entry:<id>/batch:<id>/cp:<名称>/哈希前缀，默认读取前 200 行）；不传 path 时可传入 batch:<id>、cp:<名称> 或 turn:latest / turn:<id> 查看该批次、里程碑或 AI 轮次修改的文件清单与增删行统计。',
      promptSnippet: 'Read a file slice at a historical revision, or inspect a batch/checkpoint/AI turn summary (git show equivalent)',
      parameters: schema({
        rev: revSpec,
        path: Type.Optional(relPath),
        session: Type.Optional(Type.String({ minLength: 1, description: '配合 rev="turn:..." 使用，默认 "current"。' })),
        start_line: Type.Optional(Type.Integer({ minimum: 1, description: '1-based 起始行号，默认 1。' })),
        end_line: Type.Optional(Type.Integer({ minimum: 1, description: '1-based 结束行号（单次最多 500 行）。' })),
        include_stat: Type.Optional(Type.Boolean({ description: '查看 batch/turn 时是否附带增删行统计，默认 true。' })),
      }),
      execute: call('show'),
    },
    {
      name: 'folio_history_diff',
      label: '对比历史版本差异',
      description: '类似 git diff：对比单文件任意两个版本（支持 WORKTREE/DRAFT/HEAD/HEAD~N/entry:<id>/cp:<名称>/哈希），或对比一个 batch/turn 的改动，或对比里程碑与当前工作区/另一里程碑的多文件差异。单文件省略 from/to 时自动优先对比 HEAD→WORKTREE（或 HEAD→DRAFT），无未记录改动时对比 HEAD~1→HEAD。多文件默认先返回 stat 摘要。',
      promptSnippet: 'Compare two revisions, worktree/draft, a batch/turn, or checkpoints with stat or unified diff (git diff equivalent)',
      parameters: schema({
        path: Type.Optional(relPath),
        from: Type.Optional(revSpec),
        to: Type.Optional(revSpec),
        batch_id: Type.Optional(Type.Integer({ minimum: 1 })),
        session: Type.Optional(Type.String({ minLength: 1, description: '配合 turn 使用，默认 "current"。' })),
        turn: Type.Optional(Type.String({ minLength: 1, description: 'AI 轮次 ID、"latest" 或 "batch:<id>"。' })),
        stat_only: Type.Optional(Type.Boolean({ description: '仅返回文件级增删行统计，不输出完整 diff。' })),
        context_lines: Type.Optional(Type.Integer({ minimum: 0, maximum: 20, description: '上下文行数，默认 3。' })),
        max_chars: Type.Optional(Type.Integer({ minimum: 500, maximum: 40000, description: 'diff 最大字符预算，默认 12000。' })),
      }),
      execute: call('diff'),
    },
    {
      name: 'folio_history_search',
      label: '检索历史版本内容',
      description: '类似 git log -S / 历史全文检索：跨所有本地历史快照与固定里程碑搜索文本（支持字面量与正则），找回曾被删除或修改的段落。返回文件路径、可直接用于 show/diff/restore 的规范引用 rev、时间、来源和匹配行。',
      promptSnippet: 'Search literal text or regex across historical snapshots and pinned checkpoints (git log -S / grep equivalent)',
      parameters: schema({
        query: Type.String({ minLength: 1, description: '搜索关键词或正则表达式。' }),
        regex: Type.Optional(Type.Boolean({ description: '是否将 query 作为正则解析，默认 false。' })),
        case_sensitive: Type.Optional(Type.Boolean({ description: '是否区分大小写，默认 false。' })),
        path: Type.Optional(relPath),
        path_prefix: Type.Optional(Type.String({ minLength: 1, description: '限定目录前缀。' })),
        sources: Type.Optional(Type.Array(sourceKind, { minItems: 1, maxItems: 5 })),
        since: Type.Optional(timeBound),
        until: Type.Optional(timeBound),
        limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 200, description: '最多返回匹配条数，默认 30。' })),
      }),
      execute: call('search'),
    },
    {
      name: 'folio_history_checkpoint',
      label: '管理历史里程碑',
      description: '类似 git tag + 多文件安全快照：创建、列出、查看、更新或删除命名里程碑（pinned 里程碑受防清理保护）。大范围修改前建议主动 create 里程碑。create 支持传 paths（文件或目录列表）或 scope: "recent_turn"；遇到编辑器未保存草稿默认拒绝，可显式传 include_unsaved: true 直接抓取草稿快照。删除已固定里程碑前会自动向用户确认。',
      promptSnippet: 'Create, list, inspect, update, or delete named multi-file history checkpoints/milestones (git tag equivalent)',
      parameters: schema({
        action: Type.Union([
          Type.Literal('create'),
          Type.Literal('list'),
          Type.Literal('get'),
          Type.Literal('update'),
          Type.Literal('delete'),
        ]),
        name: Type.Optional(Type.String({ minLength: 1, description: 'create 时的里程碑名称（必填）。' })),
        name_or_id: Type.Optional(Type.String({ minLength: 1, description: 'get/update/delete 时的名称或编号。' })),
        new_name: Type.Optional(Type.String({ minLength: 1, description: 'update 时的新名称。' })),
        note: Type.Optional(Type.String({ description: '里程碑说明备注。' })),
        pinned: Type.Optional(Type.Boolean({ description: '是否固定以防自动清理，create 默认 true。' })),
        paths: Type.Optional(Type.Array(Type.String({ minLength: 1 }), { minItems: 1, maxItems: 200, description: 'create 时要快照的文件或目录相对路径列表。' })),
        scope: Type.Optional(Type.Literal('recent_turn', { description: '不传 paths 时可传 recent_turn 自动快照本会话最近一轮 AI 修改的文件。' })),
        include_unsaved: Type.Optional(Type.Boolean({ description: 'create 遇到编辑器未保存草稿时是否直接抓取内存草稿（不落盘），默认 false。' })),
        path: Type.Optional(relPath),
        limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 200 })),
        cursor: Type.Optional(cursorType),
      }),
      async execute(toolCallId, params, signal) {
        if (params.action === 'delete') {
          const key = params.name_or_id ?? params.name;
          if (!key) return toolResult(await request('checkpoint', params, signal));
          const info = await request('checkpoint', { action: 'get', name_or_id: key }, signal);
          if (info.status !== 'ok') return toolResult(info);
          if (info.pinned) {
            const lines = [
              `名称：${info.name}`,
              ...(info.note ? [`备注：${info.note}`] : []),
              `包含文件：${info.file_count ?? 0} 个`,
              '',
              '删除已固定的里程碑后，不再被常规历史引用的旧版本内容可能会随保留策略自动清理。',
            ];
            const ok = await confirm('删除已固定的历史里程碑？', lines.join('\n'), { toolCallId, signal });
            if (!ok || signal?.aborted) return toolResult(cancelled());
          }
        }
        return toolResult(await request('checkpoint', params, signal));
      },
    },
    {
      name: 'folio_history_restore',
      executionMode: 'sequential',
      label: '安全恢复历史版本',
      description: '类似 git restore / git revert：将文件恢复到指定历史版本（files）、恢复命名里程碑（checkpoint），或撤回某次 AI 修改轮次（turn，新建文件将安全移入废纸篓）。支持 dry_run: true 仅预检冲突与增删统计；实际恢复前自动预检并弹窗请用户确认（完全访问时免确认），严格拒绝未保存草稿与外部冲突，恢复操作本身会写入历史以便再次撤回。恢复已删除文件需显式传 recreate_missing: true。',
      promptSnippet: 'Safely restore files to a revision, restore a checkpoint, or undo an AI turn with preflight and confirmation (git restore equivalent)',
      parameters: schema({
        files: Type.Optional(Type.Array(schema({
          path: relPath,
          rev: revSpec,
        }), { minItems: 1, maxItems: 50 })),
        checkpoint: Type.Optional(Type.String({ minLength: 1, description: '要恢复的里程碑名称或 cp:<名称>。' })),
        paths: Type.Optional(Type.Array(relPath, { minItems: 1, maxItems: 50, description: '恢复 checkpoint 时可选的文件子集过滤。' })),
        turn: Type.Optional(schema({
          session: Type.Optional(Type.String({ minLength: 1, description: '会话 ID，默认 "current"。' })),
          turn: Type.String({ minLength: 1, description: 'AI 轮次 ID、"latest" 或 "batch:<id>"。' }),
          paths: Type.Optional(Type.Array(relPath, { minItems: 1, maxItems: 50 })),
        })),
        dry_run: Type.Optional(Type.Boolean({ description: 'true 时仅预检状态与增删行统计，不修改任何文件。' })),
        recreate_missing: Type.Optional(Type.Boolean({ description: '允许原子重建已在磁盘上删除的目标文件，默认 false。' })),
      }),
      async execute(toolCallId, params, signal) {
        if (params.dry_run) {
          return toolResult(await request('restore', { ...params, dry_run: true }, signal));
        }
        const preview = await request('restore', { ...params, dry_run: true }, signal);
        if (preview.status === 'cancelled' || preview.status === 'error') {
          return toolResult(preview);
        }
        const readyFiles = (preview.files ?? []).filter(f => f.status === 'ready');
        if (readyFiles.length === 0) {
          return toolResult(preview);
        }
        const title = readyFiles.length === 1
          ? `确认恢复 ${readyFiles[0].path} 的历史版本？`
          : `确认恢复 ${readyFiles.length} 个文件的历史版本？`;
        const ok = await confirm(title, buildRestoreConfirmMessage(preview), { toolCallId, signal, historyApproval: true });
        if (!ok || signal?.aborted) return toolResult(cancelled());

        const expected_revisions = Object.fromEntries(
          readyFiles.map(file => [file.path, file.current_revision ?? null]),
        );
        const queuePaths = await collectMutationQueuePaths(cwd, readyFiles.map(f => f.path));
        return toolResult(await runInMutationQueue(
          queuePaths,
          () => request('restore', { ...params, dry_run: false, expected_revisions }, signal),
        ));
      },
    },
  ];
}

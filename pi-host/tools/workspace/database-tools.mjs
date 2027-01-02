/** Structured query, property update, and `.base` creation tools for Folio document databases. */
import { Type } from '@sinclair/typebox';
import { toolResult } from '../tool-result.mjs';

const relPath = Type.String({
  minLength: 1,
  description: '当前 Folio 项目内的相对路径（如 papers/attention.md 或 papers/reading.pdf）。',
});
const basePath = Type.String({
  minLength: 1,
  description: '当前 Folio 项目内的 .base 数据库视图文件路径（如 文献管理.base）。',
});
const parameters = fields => Type.Object(fields, { additionalProperties: false });

const filterOpSchema = Type.Union([
  'is',
  'is_not',
  'contains',
  'not_contains',
  'gt',
  'ge',
  'lt',
  'le',
  'before',
  'after',
  'is_empty',
  'is_not_empty',
  'has_any',
  'has_all',
  'has_none',
].map(op => Type.Literal(op)));

const filterConditionSchema = parameters({
  column: Type.String({ minLength: 1, description: '内置列名（$title/$kind/$folder/$tags/$modified/$backlinks）或自定义属性名。' }),
  op: filterOpSchema,
  value: Type.Optional(Type.Union([
    Type.String(),
    Type.Number(),
    Type.Boolean(),
    Type.Array(Type.String()),
  ])),
});

const sortRuleSchema = parameters({
  column: Type.String({ minLength: 1 }),
  descending: Type.Optional(Type.Boolean()),
});

const propertyTypeSchema = Type.Union([
  'text',
  'number',
  'select',
  'multi_select',
  'date',
  'bool',
  'url',
].map(t => Type.Literal(t)));

export function databaseTools(request) {
  const call = operation => async (_id, params, signal) =>
    toolResult(await request(operation, params, signal));

  return [
    {
      name: 'folio_database_query',
      label: '查询文档数据库',
      description: '查询 Folio 项目内文档及其 Frontmatter / 自定义属性。可指定已有 .base 视图文件（自动沿用其数据源与筛选排序），或按目录、标签、文件类型、筛选条件、排序与关键字检索，返回行属性、推断字段与分组统计。',
      parameters: parameters({
        base_path: Type.Optional(basePath),
        view_id: Type.Optional(Type.String({ minLength: 1 })),
        folder: Type.Optional(Type.String({ description: '限定项目内相对目录，留空表示全项目。' })),
        include_subfolders: Type.Optional(Type.Boolean()),
        tags: Type.Optional(Type.Array(Type.String())),
        file_kinds: Type.Optional(Type.Array(Type.String())),
        filter_logic: Type.Optional(Type.Union([Type.Literal('and'), Type.Literal('or')])),
        filters: Type.Optional(Type.Array(filterConditionSchema)),
        sorts: Type.Optional(Type.Array(sortRuleSchema)),
        search: Type.Optional(Type.String()),
        limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 500 })),
      }),
      execute: call('query'),
    },
    {
      name: 'folio_database_get_properties',
      label: '批量读取文档属性',
      description: '读取指定一组项目文档（.md Frontmatter、.pdf/.canvas 自定义属性、Folio 标签与元信息）的结构化属性。',
      parameters: parameters({
        paths: Type.Array(relPath, { minItems: 1 }),
      }),
      execute: call('get_properties'),
    },
    {
      name: 'folio_database_set_properties',
      label: '批量更新文档属性',
      description: '批量写入或删除项目文档的属性。Markdown 自动无损同步至 YAML Frontmatter（已打开文档直连内存草稿）；PDF/Canvas 等非 Markdown 文档持久化在项目元数据索引中；传 tags 可同步更新 Folio 标签。',
      parameters: parameters({
        updates: Type.Array(parameters({
          path: relPath,
          set: Type.Optional(Type.Record(
            Type.String({ minLength: 1 }),
            Type.Union([
              Type.String(),
              Type.Number(),
              Type.Boolean(),
              Type.Null(),
              Type.Array(Type.String()),
            ]),
          )),
          remove: Type.Optional(Type.Array(Type.String({ minLength: 1 }))),
          tags: Type.Optional(Type.Array(Type.String())),
        }), { minItems: 1 }),
      }),
      execute: call('set_properties'),
    },
    {
      name: 'folio_database_create_base',
      label: '创建 .base 数据库视图文件',
      description: '在项目内创建 .base 文档数据库视图文件（支持 auto 按目录/标签/类型自动收集，或 manual 自选跟踪文件清单，以及字段 schema 与多视图配置）。',
      parameters: parameters({
        path: basePath,
        source: Type.Optional(parameters({
          mode: Type.Optional(Type.Union([Type.Literal('auto'), Type.Literal('manual')])),
          folder: Type.Optional(Type.Union([Type.String(), Type.Null()])),
          include_subfolders: Type.Optional(Type.Boolean()),
          tags: Type.Optional(Type.Array(Type.String())),
          file_kinds: Type.Optional(Type.Array(Type.String())),
          files: Type.Optional(Type.Array(relPath)),
        })),
        properties: Type.Optional(Type.Array(parameters({
          key: Type.String({ minLength: 1 }),
          label: Type.Optional(Type.String()),
          ty: Type.Optional(propertyTypeSchema),
          options: Type.Optional(Type.Array(parameters({
            value: Type.String({ minLength: 1 }),
            color: Type.Optional(Type.Integer({ minimum: 0, maximum: 7 })),
          }))),
        }))),
        views: Type.Optional(Type.Array(Type.Record(Type.String(), Type.Any()), {
          description: '视图配置数组；每项支持 kind: "table"（缺省）或 "board"（看板可配置 group_by、card_fields、show_unset_lane、collapsed_lanes、hidden_lanes）。',
        })),
        overwrite: Type.Optional(Type.Boolean()),
      }),
      execute: call('create_base'),
    },
    {
      name: 'folio_database_update_base_files',
      label: '更新 .base 自选跟踪文件列表',
      description: '更新已有 .base 的跟踪清单。set_files 替换清单并优先于增删，否则先添加再移出。添加或重置默认切到 manual，可显式指定 mode。added 和 removed 为实际净增减数。原文件保持不变。',
      parameters: parameters({
        path: basePath,
        mode: Type.Optional(Type.Union([Type.Literal('auto'), Type.Literal('manual')])),
        add_files: Type.Optional(Type.Array(relPath)),
        remove_files: Type.Optional(Type.Array(relPath)),
        set_files: Type.Optional(Type.Array(relPath)),
      }),
      execute: call('update_base_files'),
    },
  ];
}

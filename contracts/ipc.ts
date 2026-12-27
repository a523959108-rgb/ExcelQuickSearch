// ExcelQuickSearch v3.1。此文件只定义跨进程消息类型。行号从 1 开始。桌面引擎使用数字文件 ID 与修订号。
// 每个命令只接收一个 req 对象。后端校验路径凭据、修订号、范围、排序和可访问字段。
export type Id = string
export type Ticket = string // 原生选择器给出的短期凭据，绑定路径、访问方式、当前窗口
export type IsoTime = string
export type Empty = Record<string, never>
type Cmd<Request, Response> = { req: Request, result: Response }
export type Revision = { dbId: Id, revision: string }
export type QueryRef = Revision & { queryId: Id }
export type Job = { jobId: Id }
export type Failure = {
  code: 'INVALID_INPUT' | 'QUERY_EXPIRED' | 'STALE_REVISION' | 'SOURCE_UNAVAILABLE'
    | 'SOURCE_CHANGED' | 'AMBIGUOUS' | 'NOT_PERMITTED' | 'UNSUPPORTED' | 'INDEX_FAILED'
    | 'LOCKED' | 'WRONG_KEY' | 'PROTECTED' | 'SESSION_EXPIRED' | 'BLOCK_OVERLAP'
    | 'NO_SPACE' | 'INTEGRITY' | 'CANCELLED' | 'BUSY' | 'IO_ERROR'
  message: string, retryable: boolean, field?: string
}

export type BootstrapConfig = {
  dbPath?: string, isPortable: boolean, autoSyncOnStartup: boolean, watchRealtime: boolean,
  globalHotkeyEnabled: boolean, globalHotkey: string, trayEnabled: boolean,
  preferredOffice: 'auto' | 'excel' | 'wps', theme: 'light' | 'dark' | 'system'
}
export type BatchMode = 'lookup' | 'reconcile'
export type Stats = Revision & {
  dbPath: string, schemaVersion: 4, sizeBytes: number, encrypted: boolean, busy: boolean,
  fileCount: number, sheetCount: number, rowCount: number, failedFiles: number,
  staleFiles: number, protectedFiles: number, lastIndexedAt?: IsoTime, lastBatchMode: BatchMode
}
export type Workspace = {
  id: Id, rootPath: string, enabled: boolean, state: 'online' | 'offline' | 'error',
  fileCount: number, rowCount: number, lastScan?: IsoTime, errorMsg?: string
}
export type Source = { fileId: Id, sheetName: string, blockKey: string }
// 仅用户在本机受控对话框主动授权后才签发。会话到期、锁库或切库立即作废。
export type ReadSession = { sessionId: Id, fileId: Id, expiresAt: IsoTime, memoryOnly: true }
export type Origin = {
  filePath: string, fileName: string, sheetName: string, blockKey: string, excelRowNum: number,
  firstColumnNum: number, rangeA1?: string, memoryOnly?: true,
  state: 'current' | 'pending' | 'offline' | 'error' | 'missing' | 'unverified' | 'protected'
  physicalStartLine?: number, hiddenSheet?: boolean, hiddenRow?: boolean, lastGoodAt?: IsoTime
}
export type FileInfo = {
  id: Id, workspaceId: Id, fileName: string, filePath: string, status: Origin['state'],
  errorMsg?: string, sheetCount: number, rowCount: number, lastGoodAt?: IsoTime
}
// 单一表块按独立 ID 持久化。业务键为有序列 ID 数组，空数组表示未设置。
export type SheetRule = {
  blockKey: Id, rangeA1: string, headerRowNum: number, headerDepth: number,
  businessKeyColumns: Id[], includeHiddenSheet?: boolean, visibleSourceOnly?: boolean, encoding?: string, delimiter?: string
}
export type RulePreview = {
  rule: SheetRule, columns: Column[], sampleRows: string[][], warnings: string[],
  keyReview: { scope: 'sample' | 'complete', checkedRows: number, incompleteRows: number, duplicateRows: number }
}
export type Column = { id: Id, header: string, sourceLetter?: string, empty?: boolean }
export type Group = {
  groupKey: string, schemaHash: string, title: string, columns: Column[], totalMatched: number | null, empty?: string[]
}
export type Enhancement = 'pinyin' | 'initials' | 'abbr' | 'subsequence' | 'typo'
export type MatchReason = {columnId: Id, kind: Enhancement | 'direct' | 'formula', term: string, description: string}
export type Row = {
  pinId?: number | null, supplemented?: boolean,
  primaryMatch?: 'main' | 'same' | 'different' | 'unpaired' | 'empty' | 'keyOnly',
  differentColumns?: string[], primaryValues?: Record<string,string>, primaryLocation?: string,
  id: Id, source: Origin, sourceRef?: Source, values: string[], matchedColumns: Id[],
  matchedKeywords: string[], reasons?: MatchReason[], hiddenColumns?: Id[], warnings?: string[],
  note?: string, snapshotGroup?: string, updatedAt?: IsoTime, capturedAt?: IsoTime,
  selectedColumnIds?: Id[], types?: ('string' | 'date' | 'number' | 'boolean' | 'empty' | 'error')[],
  units?: (string | null)[], rawValues?: (string | null)[], inheritedColumns?: Id[]
}
export type PageReq = { cursor?: string, limit?: number }
export type Page<T> = { items: T[], nextCursor?: string, total: number | null }
export type SheetRef = { fileId: Id, sheet: string }
export type Scope = {
  filters?: {column:string, group?:string, value:string, exact?:boolean, values?:string[], missing?:boolean}[],
  filtersLocked?: boolean, expandPrimary?: boolean,
  sheetScope?: SheetRef[], primaryFields?: string[], primarySource?: SheetRef, dedup?: 'row',
  workspaceIds?: Id[], fileIds?: Id[], fileFilter?: string, sheetFilter?: string,
  blocks?: Source[], readSessionIds?: Id[],
  includeMissing?: boolean, includeStale?: boolean, visibleSourceOnly?: boolean
}
export type GroupBy = 'schema' | 'sheet' | 'union'
export type MatchMode = 'contains' | 'exact'
export type VersionBlock = {fileId:number, sheet:string, block:string, memoryOnly?:boolean}
export type VersionOptions = {dbId?:string, revision?:number, session?:string, includeHidden?:boolean}
export type VersionSource = VersionBlock & {
  workspaceId: number, file: string, path: string, rows: number, headers: string[],
  hidden?: boolean, range?: string, locked?: boolean,
  keyColumns: string[], createdMs: number | null, modifiedMs: number
}
type ChangeCounts = {changedCells: number, added: number, removed: number}
export type VersionChangeKind = 'all'|'modified'|'net'|'restored'|'rows'|'pending'
// column 是 headers 中从 0 开始的下标。曾还原后又改走的格子也计入净变化。
export type VersionFieldChanges = {column:number, changedCells:number, changes:number, net:number, restored:number}
export type VersionComparison = VersionOptions & {
  sources: (VersionBlock & {mappedKeys?: string[]})[], keys: string[],
  offset?: number, limit?: number, filter?: string, changesOnly?: boolean,
  changeKind?: VersionChangeKind, changeField?: string
}
// 默认全量。filtered 跨页导出命中明细，排除整表结构变化。
export type VersionDiffExport = {format:'xlsx', fileName:string, versionDiff:VersionComparison & {
  dbId:string, revision:number, exportScope?:'all'|'filtered'
}}
export type VersionCoverage = {total:number, duplicate:number, missing:number, pending:number}
export type VersionPage = {
  coverage:VersionCoverage[], structure:{version:number, field:string, added:boolean}[],
  revision: number, headers: string[], total: number,
  stats: ChangeCounts & {changes: number, ambiguous: number, byVersion: ChangeCounts[]},
  fieldChanges: VersionFieldChanges[], matchedDetails: number,
  rows: {key: string, status: 'same'|'changed'|'added'|'removed'|'ambiguous',
    rowNumbers: (number|null)[], cells: {count: number, excluded?:boolean, values: (string|null)[]}[]}[]
}
export type SourceFilter = {column: string, values: string[]}
export type SearchReq = Scope & {
  screenId?: number,
  sourceFilters?: SourceFilter[],
  linkedCell?: {keyMode?:KeyMode, targetRefs?:TargetRef[],source: SheetRef & {block?:string}, blocks?:VersionBlock[], column: string, value: string, matchMode: MatchMode, targets?: string[]},
  query: string, groupBy: GroupBy, matchMode?: MatchMode, aliasSet?: string,
  enhancements?: Enhancement[],
  searchFormulas?: boolean
}
export type BatchReq = Scope & {
  withinQuery?: string, itemsOnly?: boolean,
  screenId?: number,
  entries: string[], groupBy: GroupBy,
  columnFilter?: string, columnExact?: boolean, aliasSet?: string, returnColumns?: string[]
} & (
  | { mode: 'lookup', matchMode: MatchMode }
  | { mode: 'reconcile', matchMode: MatchMode }
)
export type Result = QueryRef & {
  sheetCounts?: (SheetRef & {count: number})[], duplicates?: number, supplementCount?: number,
  totalMatchedRows: number | null, groups: Page<Group>, firstPage?: { groupKey: string, rows: Page<Row> },
  tookMs: number, warnings: string[], memoryOnly: boolean, suggestions?: {ref: QueryRef, count: number | null}
}
export type BatchResult = Result & {
  mainHeaders: string[], main: ReconcileRow[], detailCount: number,
  inputRows: number, uniqueCount: number, matchedKeywords: string[], unmatchedKeywords: string[]
}
export type ReconcileRow = {
  inputRow: number, raw: string, status: 'blank' | 'none' | 'one' | 'many',
  duplicate: boolean, count: number, output: string[], matched: string, note: string
}
export type ViewRule = {
  groupKey: string, filters: {columnId: Id, mode: MatchMode, value: string}[],
  sort?: {columnId: Id, direction: 'asc' | 'desc', type: 'auto' | 'number' | 'text' | 'date'}
}
export type SnapshotKind = 'pin' | 'collection'
// 只对应已消失的已选字段。null 表示用户明确移除该列，至少保留一个交付字段。
export type SnapshotFieldMapping = { from: string, to: string | null }
export type SnapshotCandidateRequest = {id: number, dbId: string, query: string, revision: number, limit: number, offset: number}
export type SnapshotReq = { kind: SnapshotKind, groupName?: string, groupBy: GroupBy }
export type SnapshotCheck = {
  id: Id, status: 'unchanged' | 'modified' | 'reordered' | 'moved' | 'missing' | 'ambiguous' | 'unverified',
  reason?: 'protected' | 'offline' | 'stale' | 'changedRules' | 'missingKey' | 'duplicateKey' | 'readError',
  changedColumns: Id[], candidates: { candidateId: Id, source: Origin, headers: string[], values: string[] }[]
}

// 选择范围与导出列独立。每个 groupKey 限定一组数据。跨页由后端基于固定修订解析。
export type RowSelection =
  | { mode: 'allFiltered', exceptIds?: Id[] }
  | { mode: 'ids', ids: Id[] }
  | { mode: 'range', firstId: Id, lastId: Id }
export type Selection = {
  ref: QueryRef,
  groups: { groupKey: string, rows: RowSelection, columnIds: Id[] }[]
} | {
  ref: QueryRef, allGroups: true, projectionBySchema: Record<string, Id[]>, fallback: 'defaultVisible'
}
export type ExtraColumn = 'fileName' | 'sheetName' | 'blockKey' | 'excelRowNum' | 'matchedKeywords'
  | 'note' | 'inputRow' | 'status' | 'sourceState'
export type Projection = { extras: ExtraColumn[], templateName?: string }
export type Payload =
  | { type: 'selection', selection: Selection }
  | { type: 'reconcile', ref: QueryRef, part: 'main' | 'detail' | 'both' }
  | { type: 'unmatched', ref: QueryRef }
export type CopyReq = Projection & {
  payload: Payload, includeHeader: boolean, mode: 'excel' | 'im_card' | 'markdown' | 'custom',
  delimiter?: string, template?: string
}
export type ExportPlan = Projection & {
  payload: Payload
  // 仅在用户确认映射后合并别名。按组、列 ID 给出，后端在预览阶段校验表内冲突。
  outputNamesByGroup?: Record<Id, Record<Id, string>>
  csvTextPolicy?: 'protect' | 'originalConfirmed'
} & (
  | { format: 'xlsx', strategy: 'multi_sheet' | 'merged_single_sheet' }
  | { format: 'csv', strategy: 'multi_file' | 'merged_single_sheet' }
)
export type ExportReq = ExportPlan & { destination: Ticket }
export type ExportReceipt = {
  files: { name: string, ticket: Ticket, tables: {name: string, dataRows: number}[] }[],
  warnings: string[]
}
export type PreferenceType = 'history' | 'favorite' | 'tabs' | 'alias' | 'copy_template'
  | 'export_template' | 'columns' | 'settings' | 'layout'
export type Preference = {category: PreferenceType, name: string, body: unknown}
export type JumpTarget = {ref: QueryRef, rowId: Id} | {snapshotId: Id, dbId: Id}

// 设置、建库和本地维护。secretRef 在受控解锁流程获取，不记录口令。
export type QuickCondition = {name:string, query:string}
export type TargetRef = VersionBlock & {index:number,name:string}
export type KeyMode = "auto"|"whole"|"name"|"code"
export type KeyExamples = {samples:{row:number,raw:string,key:string}[],rule:string,limited:boolean}
export type LookupPreset = {
  name:string, lookup:{source:VersionBlock, blocks?:VersionBlock[], preferredFields:string[], filter:string,
    sourceFilters?:{column:string,values:{key:string,label:string}[]}[],matchMode:MatchMode,mappings:Record<string,string[]>,targetRefs?:Record<string,TargetRef[]>,keyModes?:Record<string,KeyMode>},
  parts:{ref:VersionBlock,path:string,headers:string[],order?:string[]}[], onlineOnly?:boolean,visibleOnly?:boolean,
  hideEmpty?:boolean,master?:{hidden:string[],frozen:string[]}
}
export type DeskPreferences = {
  lookupPresets?:LookupPreset[],
  alignmentMode?:"plain"|"cpu"|"gpu", quickConditions?:QuickCondition[] | null, lookupHideEmpty?:boolean,
  masterColumns?:Record<string,{hidden:string[], frozen:string[]}>,
  columns?:Record<string,{order?:string[], width?:Record<string,number>}>
}
export type AlignmentStatus = 'one' | 'many' | 'none' | 'blank'
export type AlignmentReq = {
  keyMode?:KeyMode,
  dbId:string, revision:number, source:VersionBlock & {column:string}, target:VersionBlock & {column:string},
  query:string, sourceFilters?:SourceFilter[], visibleOnly?:boolean, onlineOnly?:boolean,
  offset:number, limit:number, hideEmpty:boolean, uniqueTargets?:boolean, status:'all' | AlignmentStatus
}
export type AlignmentPage = Record<AlignmentStatus,number> & {
  items:{left:string[], right:string[], sourceRow:number, targetRow:number|null,
    status:AlignmentStatus, ordinal:number, count:number, sourceCount:number, key:string}[],
  total:number, details:number, distinct:number, empty:string[], revision:number, stale:boolean
}
export type StorageInfo = {
  size:number, main:number, free:number, compactIndex:boolean, warning:string, encrypted:boolean, portable:boolean,
  settings:{startup:boolean, watch:boolean, minutes:number, backupDir:string|null, backupKeep:number,
    backupDays:number, hotkey:boolean, shortcut:string, tray:boolean, suite:string}
}
// 桌面端 invoke("engine_cmd" | "admin", {op, args}) 中 args 对应下列 req。
export interface DesktopEngineCommands {
  align_preview: Cmd<Omit<AlignmentReq,"offset"|"limit"|"status"|"hideEmpty">,{source:KeyExamples,target:KeyExamples,requiresMode:boolean}>
  align: Cmd<AlignmentReq, AlignmentPage>
  // 整数键和匹配区间均为 little-endian u32，Base64 传输。
  align_prepare: Cmd<AlignmentReq & {gpu:boolean}, {
    planId:string, revision:number, sourceCount:number, targetCount:number, threads:number,
    sourceKeys?:string, targetKeys?:string, reason?:string
  }>
  align_page: Cmd<AlignmentReq & {planId:string, ranges?:string}, AlignmentPage & {
    backend:'cpu'|'gpu', threads:number, reason?:string
  }>
  align_drop: Cmd<{planId:string}, null>
  redis: Cmd<{action:'status'|'enable'|'disable'|'probe'|'clear'}, {
    enabled:boolean, message:string, entries:number, hits:number, writes:number, skipped:number
  }>
  cancel_screen: Cmd<{screenId:number}, null>
  set: Cmd<{dbId:string} & DeskPreferences, DeskPreferences & {dbId:string,revision:number}>
}
// 直接 invoke('field_advice', req)
export type FieldAdvice = Cmd<{column:string, names:string[], npu:boolean}, {
  device:'CPU'|'NPU', reason:string, elapsedMs:number, maxError:number|null,
  items:{name:string,score:number,why:string}[]
}>
export interface DesktopAdminCommands {
  version_unlock: Cmd<{dbId:string, revision:number, session:string, id:number}, VersionSource[]>
  version_clear: Cmd<{session:string}, null>
  info: Cmd<Empty, StorageInfo>
  compact: Cmd<Empty, number>
  diagnostics: Cmd<Empty, string>
  clear_log: Cmd<Empty, string>
  export_log: Cmd<Empty, true|null>
  ui_event: Cmd<{failed:boolean, elapsed:number, scope:number}, null>
}
export interface Commands extends DesktopEngineCommands, DesktopAdminCommands {
  get_bootstrap_config: Cmd<Empty, BootstrapConfig>
  update_app_settings: Cmd<Partial<Omit<BootstrapConfig, 'dbPath' | 'isPortable'>>, BootstrapConfig>
  init_database_first_run: Cmd<{
    mode: 'create' | 'open_existing', db: Ticket, secretRef?: Ticket
  }, Stats>
  get_index_stats: Cmd<Empty, Stats>
  migrate_database: Cmd<{target: Ticket}, Job>
  switch_existing_database: Cmd<{db: Ticket, secretRef?: Ticket}, Stats>
  vacuum_database: Cmd<Empty, Job>
  backup_database: Cmd<{destination: Ticket, secretRef?: Ticket}, Job>
  restore_database: Cmd<{backup: Ticket, destination: Ticket, secretRef?: Ticket}, Job>
  set_database_encryption: Cmd<{
    mode: 'enable' | 'change' | 'disable', currentSecretRef?: Ticket, newSecretRef?: Ticket
  }, Job>
  lock_database: Cmd<Empty, void>
  unlock_database: Cmd<{secretRef: Ticket}, Stats>

  list_workspaces: Cmd<Empty, Workspace[]>
  add_workspace: Cmd<{root: Ticket}, Workspace>
  toggle_workspace: Cmd<{workspaceId: Id, enabled: boolean}, Workspace>
  remove_workspace: Cmd<{workspaceId: Id}, void>
  relocate_workspace: Cmd<{workspaceId: Id, root: Ticket}, Job>
  list_sheets: Cmd<{fileId: Id, sessionId?: Id}, {sheetName: string, hidden: boolean | null, blocks: SheetRule[], warnings: string[]}[]>
  list_indexed_files: Cmd<PageReq & {workspaceId?: Id, status?: FileInfo['status']}, Page<FileInfo>>
  trigger_reindex: Cmd<{workspaceId?: Id, fileIds?: Id[], forceFull: boolean}, Job>
  preview_sheet_raw_rows: Cmd<{
    fileId: Id, sheetName: string, startRow?: number, maxRows?: number, sessionId?: Id
  }, {startRow: number, rows: string[][], rules: SheetRule[]}>
  preview_sheet_rules: Cmd<{
    fileId: Id, sheetName: string, rules: SheetRule[], sessionId?: Id
  }, {blocks: RulePreview[], expectedRevision: string}>
  // 仅增改 rules 中列出的表块。删除必须显式提供 blockKey。临时会话规则不写数据库。
  set_header_override: Cmd<{
    fileId: Id, sheetName: string, rules: SheetRule[], removeBlockKeys?: Id[],
    expectedRevision: string, sessionId?: Id
  }, Job>
  convert_wps_file: Cmd<{source: Ticket, destination: Ticket}, Job>
  authorize_protected_source: Cmd<{fileId: Id}, ReadSession>
  revoke_protected_source: Cmd<{sessionId: Id}, void>

  search_rows: Cmd<SearchReq, Result>
  linked_preview: Cmd<{column:string, names:string[], targets?:string[], value:string, keyMode?:KeyMode}, {requiresMode:boolean,key:string, rule:string, targets:{name:string,rule:string}[]}>
  linked_targets: Cmd<{column: string, names: string[]}, string[]>
  lookup_values: Cmd<VersionBlock & {column: string, query: string, searchValue: string,
    sourceFilters?: SourceFilter[], revision?: number, onlineOnly?: boolean, visibleOnly?: boolean},
    {items: {key: string, label: string, count: number}[], hasMore: boolean}>
  profile_values: Cmd<Scope & {group:string, column:string, query:string, searchValue?:string, screenId?:number, revision?:number, dbId?:string},
    {total:number, blank:number, missing:number, matched:number, distinct:number, unique:number|null, duplicates:number|null,
     items:{key:string, label:string, count:number}[], hasMore:boolean, capped:boolean}>
  version_catalog: Cmd<VersionOptions, VersionSource[]>
  versions: Cmd<VersionComparison & {previewKeys?:boolean}, VersionPage | Pick<VersionPage,'revision'|'coverage'>>
  set_batch_mode: Cmd<{mode: BatchMode}, {lastBatchMode: BatchMode}>
  batch_search: Cmd<BatchReq, BatchResult>
  refine_query: Cmd<{ref: QueryRef, rules: ViewRule[]}, Result>
  get_query: Cmd<{ref: QueryRef}, Result>
  get_groups: Cmd<PageReq & {ref: QueryRef}, Page<Group>>
  get_group_page: Cmd<PageReq & {ref: QueryRef, groupKey: string}, Page<Row>>
  get_batch_page: Cmd<PageReq & {ref: QueryRef}, Page<ReconcileRow>>
  get_batch_detail: Cmd<PageReq & {ref: QueryRef, inputRow: number}, Page<Row>>
  summarize_selection: Cmd<Selection, {rowCount: number, nonEmpty: number, numericCount: number,
    sum: string | null, average: string | null,
    byUnit: {unit: string, count: number, sum: string, average: string}[]}>
  close_query: Cmd<{ref: QueryRef}, void>
  cancel_request: Cmd<{requestId: Id}, void>

  list_snapshots: Cmd<SnapshotReq, Result>
  list_snapshot_groups: Cmd<{kind: SnapshotKind}, {name: string, count: number}[]>
  add_snapshots: Cmd<{
    kind: SnapshotKind, groupName: string, selection: Selection, note?: string, confirmedSuggestionIds?: Id[],
    collectionConflict?: 'skip' | 'appendFields' | 'saveCopy'
  }, {added: number, skipped: number, conflicts?: {rowId: Id, snapshotId: Id}[]}>
  update_snapshot: Cmd<{id: Id, groupName?: string, note?: string}, void>
  reorder_snapshots: Cmd<{kind: SnapshotKind, groupName: string, orderedIds: Id[]}, void>
  remove_snapshots: Cmd<{ids: Id[]}, void>
  clear_snapshot_group: Cmd<{kind: SnapshotKind, groupName: string}, void>
  check_snapshot_freshness: Cmd<{ids: Id[]}, SnapshotCheck[]>
  // 文件、工作表、可见范围均由后端从快照读取，每页按同一修订核对。
  snapshot_candidates: Cmd<SnapshotCandidateRequest, Page<Row> & {hasMore: boolean}>
  refresh_snapshot: Cmd<{id: Id, candidateId: Id, expectedRevision: string, fieldMappings?: SnapshotFieldMapping[]}, Row>

  copy_rows_to_clipboard: Cmd<CopyReq, {copiedRows: number, warnings: string[]}>
  preview_export: Cmd<ExportPlan, {
    planId: Id, tables: {name: string, dataRows: number, headers: string[], sampleRows: string[][]}[], warnings: string[]
  }>
  export_selected_table: Cmd<ExportReq & {planId: Id}, Job>
  open_export: Cmd<{file: Ticket, reveal: boolean}, void>
  open_excel_at_row: Cmd<JumpTarget, {method: 'excel_com' | 'wps_com' | 'fallback', located: boolean}>
  list_preferences: Cmd<{category: PreferenceType}, Preference[]>
  save_preference: Cmd<Preference, void>
  delete_preference: Cmd<{category: PreferenceType, name: string}, void>
  cancel_job: Cmd<Job, void>
  get_job: Cmd<Job, JobState>
}
export type JobState = Job & (
  | {state: 'running', completed: number, total?: number}
  | {state: 'succeeded', receipt?: ExportReceipt, stats?: Stats, warnings: string[]}
  | {state: 'cancelled'}
  | {state: 'failed', error: Failure}
)
export interface Events {
  'query://counted': QueryRef & {totalMatchedRows: number, groupCount: number}
  'index://progress': Job & {
    scannedFiles: number, totalFiles?: number, skippedUnchanged: number, currentFile: string, indexedRows: number
  }
  'index://done': Job & {
    durationMs: number, updatedFiles: number, skippedFiles: number, deletedFiles: number, protectedFiles: number,
    failedFiles: {filePath: string, error: string}[]
  }
  'index://file_changed': {filePath: string, action: 'upsert' | 'missing' | 'delete' | 'stale' | 'protected'}
  'protected://closed': {sessionId: Id, reason: 'expired' | 'revoked' | 'changed' | 'locked' | 'switched'}
  'job://state': JobState
  'database://changed': Stats
}
export type Envelope<K extends keyof Commands> = {
  requestId: Id, dbId?: Id, req: Commands[K]['req']
}
export type Invoke = <K extends keyof Commands>(
  command: K, envelope: Envelope<K>
) => Promise<Commands[K]['result']>

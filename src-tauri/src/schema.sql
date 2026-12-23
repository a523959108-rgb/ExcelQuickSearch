-- ExcelQuickSearch 3.1　新建空库脚本。请勿用于打开已有库或原位升级。
-- 下列连接设置也应在每个新写连接上执行。已加密库先经驱动解锁，再初始化连接。
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;
PRAGMA cache_size = -64000;

BEGIN IMMEDIATE;
PRAGMA user_version = 4;

CREATE TABLE app_meta (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    app_name TEXT NOT NULL CHECK(app_name = 'ExcelQuickSearch'),
    schema_version INTEGER NOT NULL CHECK(schema_version = 4),
    db_id TEXT NOT NULL UNIQUE,
    revision INTEGER NOT NULL CHECK(revision >= 0),
    last_batch_mode TEXT NOT NULL DEFAULT 'lookup'
        CHECK(last_batch_mode IN ('lookup','reconcile'))
);
INSERT INTO app_meta(singleton,app_name,schema_version,db_id,revision)
    VALUES(1, 'ExcelQuickSearch', 4, lower(hex(randomblob(16))), 0);

CREATE TABLE workspaces (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    root_path TEXT NOT NULL,
    path_key TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
    state TEXT NOT NULL DEFAULT 'online' CHECK(state IN ('online','offline','error')),
    last_scan_ms INTEGER,
    error_msg TEXT
);

-- 文件指针只允许引用同一文件的完整版本。跨文件误指由复合外键兜底。
CREATE TABLE files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    file_path TEXT NOT NULL,
    path_key TEXT NOT NULL UNIQUE,
    file_name TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK(state IN ('pending','ok','offline','missing','error','protected')),
    active_version_id INTEGER,
    last_attempt_ms INTEGER,
    missing_since_ms INTEGER,
    error_msg TEXT,
    CHECK(state!='protected' OR active_version_id IS NULL),
    FOREIGN KEY (id,active_version_id) REFERENCES file_versions(file_id,id)
        DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX files_workspace ON files(workspace_id);

CREATE TABLE file_versions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    state TEXT NOT NULL DEFAULT 'staging' CHECK(state IN ('staging','ready','retired')),
    mtime_ns INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL CHECK(size_bytes >= 0),
    fingerprint TEXT,
    rules_revision INTEGER NOT NULL DEFAULT 1,
    built_ms INTEGER NOT NULL,
    UNIQUE(file_id,id)
);
CREATE UNIQUE INDEX one_staging ON file_versions(file_id) WHERE state = 'staging';

-- 受保护的新版本只保留文件状态。旧文件若转为受保护，先在同一条 UPDATE 中清空活动指针。
CREATE TRIGGER deny_protected_insert BEFORE INSERT ON file_versions
WHEN EXISTS (SELECT 1 FROM files WHERE id=NEW.file_id AND state='protected')
BEGIN SELECT RAISE(ABORT,'protected file cannot be indexed'); END;
CREATE TRIGGER version_owner_immutable BEFORE UPDATE OF file_id ON file_versions
WHEN NEW.file_id!=OLD.file_id
BEGIN SELECT RAISE(ABORT,'cannot move version across files'); END;
CREATE TRIGGER forget_protected_versions AFTER UPDATE OF state ON files
WHEN NEW.state='protected'
BEGIN DELETE FROM file_versions WHERE file_id=NEW.id; END;
CREATE TRIGGER file_must_start_empty BEFORE INSERT ON files
WHEN NEW.active_version_id IS NOT NULL
BEGIN SELECT RAISE(ABORT,'initial active version must be null'); END;
CREATE TRIGGER publish_only_complete BEFORE UPDATE OF active_version_id ON files
WHEN NEW.active_version_id IS NOT NULL AND NOT EXISTS (
    SELECT 1 FROM file_versions WHERE file_id=NEW.id AND id=NEW.active_version_id AND state='ready'
)
BEGIN SELECT RAISE(ABORT,'version not publishable'); END;
CREATE TRIGGER protect_live_version BEFORE UPDATE OF state ON file_versions
WHEN NEW.state != 'ready' AND EXISTS (SELECT 1 FROM files WHERE id=OLD.file_id AND active_version_id=OLD.id)
BEGIN SELECT RAISE(ABORT,'version still published'); END;

-- 按工作表和表块持久化人工覆盖，独立于可重建的索引。
CREATE TABLE sheet_rules (
    path_key TEXT NOT NULL, sheet_name TEXT NOT NULL, block_key TEXT NOT NULL CHECK(length(trim(block_key))>0),
    rules_json TEXT NOT NULL CHECK(json_type(rules_json)='object'
        AND json_extract(rules_json,'$.blockKey') IS block_key
        AND json_type(rules_json,'$.businessKeyColumns') IS 'array'),
    updated_ms INTEGER NOT NULL,
    PRIMARY KEY(path_key,sheet_name,block_key)
);
CREATE TRIGGER deny_protected_rule_insert BEFORE INSERT ON sheet_rules
WHEN EXISTS (SELECT 1 FROM files WHERE path_key=NEW.path_key AND state='protected')
BEGIN SELECT RAISE(ABORT,'cannot persist protected session rules'); END;
CREATE TRIGGER deny_protected_rule_update BEFORE UPDATE ON sheet_rules
WHEN EXISTS (SELECT 1 FROM files WHERE path_key IN (OLD.path_key,NEW.path_key) AND state='protected')
BEGIN SELECT RAISE(ABORT,'cannot persist protected session rules'); END;
CREATE TABLE sheets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    version_id INTEGER NOT NULL REFERENCES file_versions(id) ON DELETE CASCADE,
    sheet_name TEXT NOT NULL,
    block_key TEXT NOT NULL CHECK(length(trim(block_key))>0),
    first_column_num INTEGER NOT NULL CHECK(first_column_num>=1),
    last_column_num INTEGER NOT NULL CHECK(last_column_num>=first_column_num),
    header_row_num INTEGER NOT NULL CHECK(header_row_num>=1),
    header_depth INTEGER NOT NULL DEFAULT 1 CHECK(header_depth>=0),
    last_row_num INTEGER NOT NULL CHECK(last_row_num>=header_row_num+max(0,header_depth-1)),
    key_columns_json TEXT NOT NULL DEFAULT '[]' CHECK(json_type(key_columns_json)='array'),
    headers_json TEXT NOT NULL CHECK(json_type(headers_json)='array'),
    schema_hash TEXT NOT NULL,
    meta_json TEXT NOT NULL DEFAULT '{}' CHECK(json_type(meta_json)='object'),
    CHECK(json_array_length(headers_json)=last_column_num-first_column_num+1),
    UNIQUE(version_id,sheet_name,block_key)
);
CREATE INDEX sheets_schema ON sheets(schema_hash);
CREATE TRIGGER require_staging_block BEFORE INSERT ON sheets
WHEN NOT EXISTS (SELECT 1 FROM file_versions WHERE id=NEW.version_id AND state='staging')
BEGIN SELECT RAISE(ABORT,'blocks may be added only to a staging version'); END;
-- 左右表块可共享物理行。只在行区间与列区间均相交时拒绝发布，提示重新划定。
CREATE TRIGGER disallow_overlap BEFORE INSERT ON sheets
WHEN EXISTS (SELECT 1 FROM sheets s
 WHERE s.version_id=NEW.version_id AND s.sheet_name=NEW.sheet_name
   AND s.header_row_num<=NEW.last_row_num AND NEW.header_row_num<=s.last_row_num
   AND s.first_column_num<=NEW.last_column_num AND NEW.first_column_num<=s.last_column_num)
BEGIN SELECT RAISE(ABORT,'overlapping blocks'); END;
CREATE TRIGGER sheets_immutable BEFORE UPDATE ON sheets
BEGIN SELECT RAISE(ABORT,'replace file version instead of editing a block'); END;

CREATE TABLE rows (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sheet_id INTEGER NOT NULL REFERENCES sheets(id) ON DELETE CASCADE,
    excel_row_num INTEGER NOT NULL CHECK(excel_row_num>=1),
    values_json TEXT NOT NULL CHECK(json_type(values_json)='array'),
    cell_meta_json TEXT NOT NULL DEFAULT '{}' CHECK(json_type(cell_meta_json)='object'),
    business_key TEXT CHECK(business_key IS NULL OR
       (json_type(business_key)='array' AND json_array_length(business_key)>0)),
    row_digest TEXT NOT NULL,
    tokens TEXT NOT NULL,
    UNIQUE(sheet_id,excel_row_num)
);
CREATE INDEX rows_business_key ON rows(sheet_id,business_key) WHERE business_key IS NOT NULL;
CREATE TRIGGER validate_block_row BEFORE INSERT ON rows
WHEN NOT EXISTS (SELECT 1 FROM sheets s JOIN file_versions v ON v.id=s.version_id
    WHERE s.id=NEW.sheet_id AND v.state='staging'
    AND NEW.excel_row_num BETWEEN s.header_row_num+s.header_depth AND s.last_row_num
    AND json_array_length(NEW.values_json)=json_array_length(s.headers_json)
    AND (NEW.business_key IS NULL OR json_array_length(NEW.business_key)=json_array_length(s.key_columns_json)))
BEGIN SELECT RAISE(ABORT,'row, columns or key outside block definition'); END;
-- 新库仅保存词对应的行号。应用将行与全文索引写在同一事务内。
-- 保留旧写入方传入分词时的同步触发器，兼容 0.3.1。
-- BEGIN COMPACT FTS
CREATE VIRTUAL TABLE rows_fts USING fts5(tokens,tokenize='unicode61',content='',contentless_delete=1,detail=none);
CREATE TRIGGER rows_ai AFTER INSERT ON rows WHEN NEW.tokens!='' BEGIN
    INSERT INTO rows_fts(rowid,tokens) VALUES(NEW.id,NEW.tokens);
END;
-- END COMPACT FTS
CREATE TRIGGER rows_ad AFTER DELETE ON rows BEGIN
    DELETE FROM rows_fts WHERE rowid=OLD.id;
END;
CREATE TRIGGER rows_immutable BEFORE UPDATE ON rows BEGIN
    SELECT RAISE(ABORT,'replace file version instead of editing a row');
END;

-- 搜索与核对必须先约束活动版本。历史模式显式放开 missing，绝不放开 staging。
CREATE VIEW published_rows AS
SELECT r.id AS row_id,r.sheet_id,r.excel_row_num,r.values_json,r.cell_meta_json,
       r.business_key,r.row_digest,s.sheet_name,s.block_key,s.headers_json,s.schema_hash,
       s.first_column_num,s.last_column_num,s.header_row_num,s.header_depth,s.last_row_num,s.key_columns_json,
       f.id AS file_id,f.file_path,f.file_name,f.path_key,f.active_version_id AS version_id,
       f.state AS file_state,w.id AS workspace_id,w.state AS workspace_state
  FROM workspaces w JOIN files f ON f.workspace_id=w.id
  JOIN file_versions v ON v.file_id=f.id AND v.id=f.active_version_id AND v.state='ready'
  JOIN sheets s ON s.version_id=v.id JOIN rows r ON r.sheet_id=s.id
 WHERE w.enabled=1 AND f.state!='protected';
CREATE VIEW active_rows AS SELECT * FROM published_rows WHERE file_state!='missing';

-- 图钉及收集记录独立保存。移除工作区、重建索引、替换文件版本均不级联删除。
CREATE TABLE snapshots (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK(kind IN ('pin','collection')),
    group_name TEXT NOT NULL,
    dedup_key TEXT NOT NULL,
    path_key TEXT NOT NULL, file_path TEXT NOT NULL, sheet_name TEXT NOT NULL,
    block_key TEXT NOT NULL CHECK(length(trim(block_key))>0),
    excel_row_num INTEGER NOT NULL CHECK(excel_row_num>=1),
    first_column_num INTEGER NOT NULL CHECK(first_column_num>=1),
    key_columns_json TEXT NOT NULL DEFAULT '[]' CHECK(json_type(key_columns_json)='array'),
    business_key TEXT CHECK(business_key IS NULL OR (json_type(business_key)='array'
        AND json_array_length(business_key)>0 AND json_array_length(business_key)=json_array_length(key_columns_json))),
    row_digest TEXT NOT NULL, schema_hash TEXT NOT NULL,
    headers_json TEXT NOT NULL CHECK(json_type(headers_json)='array'),
    values_json TEXT NOT NULL CHECK(json_type(values_json)='array'),
    cell_meta_json TEXT NOT NULL DEFAULT '{}' CHECK(json_type(cell_meta_json)='object'),
    matched_keywords_json TEXT NOT NULL DEFAULT '[]' CHECK(json_type(matched_keywords_json)='array'),
    projection_json TEXT NOT NULL DEFAULT '{}' CHECK(json_type(projection_json)='object'),
    note TEXT NOT NULL DEFAULT '', sort_order INTEGER NOT NULL DEFAULT 0,
    captured_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL,
    UNIQUE(kind,group_name,path_key,sheet_name,block_key,dedup_key),
    CHECK(json_array_length(headers_json)=json_array_length(values_json))
);
CREATE INDEX snapshots_order ON snapshots(kind,group_name,sort_order,id);
CREATE TRIGGER deny_protected_snapshot BEFORE INSERT ON snapshots
WHEN EXISTS (SELECT 1 FROM files WHERE path_key=NEW.path_key AND state='protected')
BEGIN SELECT RAISE(ABORT,'cannot persist protected session rows'); END;
CREATE TRIGGER deny_protected_refresh BEFORE UPDATE OF
    path_key,file_path,sheet_name,block_key,excel_row_num,first_column_num,key_columns_json,business_key,
    row_digest,schema_hash,headers_json,values_json,cell_meta_json,matched_keywords_json,projection_json
ON snapshots
WHEN EXISTS (SELECT 1 FROM files WHERE path_key IN (OLD.path_key,NEW.path_key) AND state='protected')
BEGIN SELECT RAISE(ABORT,'cannot refresh protected session rows'); END;

-- 每库配置，不存数据库口令。history 以唯一流水号命名。
CREATE TABLE preferences (
    category TEXT NOT NULL CHECK(category IN
      ('history','favorite','tabs','alias','copy_template','export_template','columns','settings','layout')),
    name TEXT NOT NULL,
    body_json TEXT NOT NULL CHECK(json_valid(body_json)),
    updated_ms INTEGER NOT NULL,
    PRIMARY KEY(category,name)
);
COMMIT;

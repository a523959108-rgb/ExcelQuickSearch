"""Persistent, typed DuckDB store for complete daily snapshots."""

from __future__ import annotations

import csv
import gzip
import hashlib
import json
import os
import sqlite3
import tempfile
import threading
import uuid
from collections import Counter
from contextlib import closing, contextmanager, nullcontext, suppress
from datetime import date, datetime
from decimal import Decimal, Inexact, localcontext
from itertools import chain, groupby
from pathlib import Path
from time import monotonic

import duckdb
from openpyxl import Workbook
from openpyxl.cell import WriteOnlyCell

import core
from ordered import ordered_rows, row_budget
from xlsx_input import open_input, worksheet_rows
from core import ExportCancelled, field_choices, json_value, parse_date_parts, sheet_columns

# All five members are native, compressed columns. Mixed Excel columns can
# retain text codes, booleans and numbers without guessing from the first rows.
CELL = "UNION(s VARCHAR, i BIGINT, m DECIMAL(38,12), n DOUBLE, b BOOLEAN)"
WIDE_EXPORT_COLUMNS = 64
FORMAT = "excel-customer-splitter/1"
STALE_IMPORT = "Excel 文件或拆分库已变化，请重新预检后再导入。"
PREVIEW_DAYS = 366
DDL = """
CREATE TABLE library_format(version VARCHAR);
CREATE TABLE batches(id VARCHAR, committed_at TIMESTAMP, input_rows BIGINT, replaced_rows BIGINT, overlap_days INTEGER);
CREATE TABLE columns_catalog(id INTEGER PRIMARY KEY, field_key VARCHAR UNIQUE, display_name VARCHAR);
CREATE TABLE sources(id BIGINT PRIMARY KEY, batch VARCHAR, path VARCHAR, sheet VARCHAR, fingerprint VARCHAR, input_rows BIGINT);
CREATE TABLE details(source_id BIGINT, source_row BIGINT, business_date DATE);
CREATE TABLE calendar(day DATE PRIMARY KEY, row_count BIGINT);
CREATE TABLE migrated_tasks(task VARCHAR PRIMARY KEY);
"""


def cancelled(event):
    if event is not None and event.is_set():
        raise ExportCancelled("任务已停止")


def row_progress(progress, label):
    """Throttle IPC by elapsed time even when one very wide row is expensive."""
    last = monotonic()

    def tick(total):
        nonlocal last
        if progress and total % 64 == 0:
            now = monotonic()
            if now - last >= 1:
                last = now
                progress(f"{label} {total:,} 行")

    return tick


def monetary(name):
    return any(word in name for word in ("金额", "流水", "价格", "费用", "余额", "单价", "代金券"))


def wire(value, money):
    value = json_value(value)
    if value is None:
        return ""
    if isinstance(value, bool):
        return "b" + str(value)
    if isinstance(value, int) and -(2**63) <= value < 2**63:
        return "i" + str(value)
    if isinstance(value, (float, int)):
        number = Decimal(str(value))
        if money and number.is_finite() and number.as_tuple().exponent >= -12 and number.adjusted() < 26:
            return "m" + str(value)
        if isinstance(value, int):
            raise ValueError(f"超出可无损存储范围的整数：{value}")
        return "n" + repr(value)
    return "s" + str(value)


def decode_sql(col):
    members = (("s", "VARCHAR"), ("i", "BIGINT"), ("m", "DECIMAL(38,12)"), ("n", "DOUBLE"), ("b", "BOOLEAN"))
    cases = " ".join(
        f"WHEN '{tag}' THEN union_value({tag} := substr({col},2)::{kind})::{CELL}" for tag, kind in members
    )
    return f"CASE left({col},1) {cases} END"


def pack_sql(col):
    # A UNION with a typed NULL casts to the four characters NULL. Extract
    # strings first so literal "NULL" survives, then drop NULL casts of any tag.
    return (f"union_tag({col})::VARCHAR || "
            f"coalesce(union_extract({col},'s'), nullif({col}::VARCHAR, 'NULL'))")


def unpack_cell(value):
    """Reverse the tagged projection used for wide sorts, without guessing from the value."""
    if value is None:
        return None
    tag, payload = value[:1], value[1:]
    if tag == "s":
        return payload
    if tag == "i":
        return int(payload)
    if tag == "m":
        return Decimal(payload)
    if tag == "n":
        return float(payload)
    if tag == "b" and payload in ("true", "false"):
        return payload == "true"
    raise ValueError("导出的单元格类型异常，请检查拆分库版本。")


def excel_cells(sheet, values):
    for value in values:
        if isinstance(value, str) and value.startswith("="):
            cell = WriteOnlyCell(sheet, value)
            cell.data_type = "s"
            yield cell
        else:
            yield value


@contextmanager
def interruptible(event):
    try:
        yield
    except (duckdb.InterruptException, sqlite3.OperationalError):
        cancelled(event)
        raise


class Utf8CsvOutput:
    """Return the actual encoded record size, including CSV quoting and line endings."""

    def __init__(self, binary):
        self.binary = binary

    def write(self, record):
        return self.binary.write(record.encode("utf-8"))


def snapshot_rows(columns, rows, event):
    """The preflight and the actual writer must agree on blanks, dates and trailing columns."""
    keys = list(columns)
    date_positions = [keys.index(k) if k in columns else None for k in ("年", "月", "日")]
    dated = None not in date_positions
    for index, (row_number, values) in enumerate(rows):
        if index % 1024 == 0:
            cancelled(event)
        values = list(values)
        if len(values) > len(keys):
            expanded = sheet_columns([*columns.values(), *([None] * (len(values) - len(keys)))])
            columns.update(expanded)
            keys = list(columns)
        values += [None] * (len(keys) - len(values))
        if not any(v is not None and str(v).strip() for v in values):
            continue
        day = parse_date_parts(*(values[i] for i in date_positions)) if dated else None
        yield row_number, values, day


def audit_row(months, day, amounts):
    """Count and sum the same numeric types on both sides of a migration."""
    month = day.isoformat()[:7] if day else "无日期"
    if month not in months:
        months[month] = [0, [0] * len(amounts), [Decimal(0)] * len(amounts)]
    month_data = months[month]
    month_data[0] += 1
    _, counts, totals = month_data
    for i, value in enumerate(amounts):
        if isinstance(value, bool) or not isinstance(value, (int, float, Decimal)):
            continue
        # JSON floats and DuckDB DOUBLEs use the same shortest round-trip
        # decimal. Never round a DOUBLE to the fixed 12-place storage type.
        counts[i] += 1
        totals[i] += Decimal(str(value))


def verify_migration(db, file_id, physical, converted, expected, task, source, event):
    metrics = [(label, col) for col, (label, (name, _)) in zip(physical, field_choices(converted).items())
               if monetary(name)]
    projection = ",".join(["business_date", *(col for _, col in metrics)])
    # Stream just the audit columns using native types. Memory use for the
    # two ledgers is proportional to months and metrics, not to detail rows.
    records = db.sql(f"SELECT {projection} FROM details WHERE source_id=?", params=[file_id])
    actual = {}
    for index, row in enumerate(iter(records.fetchone, None)):
        if index % 1024 == 0:
            cancelled(event)
        audit_row(actual, row[0], row[1:])
    for month in sorted(expected.keys() | actual.keys()):
        context = f"旧库对账失败，批次 {task}，{source}，{month}"
        old_rows, old_counts, old_sums = expected.get(month, (0, [], []))
        rows, counts, sums = actual.get(month, (0, [], []))
        if old_rows != rows:
            raise ValueError(f"{context}，旧库 {old_rows} 行，迁入 {rows} 行。")
        for i, (label, _) in enumerate(metrics):
            if old_counts[i] != counts[i] or old_sums[i] != sums[i]:
                raise ValueError(f"{context}，列「{label}」旧库 {old_counts[i]} 个数值、合计 {old_sums[i]}，"
                                 f"迁入 {counts[i]} 个数值、合计 {sums[i]}。")


def spool_rows(path, columns, rows, event, audit=False, *, progress=None, label=""):
    money = [monetary(name) for name in columns.values()]
    tick = row_progress(progress, f"{label} 已解析")
    total = longest = 0
    audit_totals = {}
    with gzip.open(path, "wb", compresslevel=1) as file:
        writer = csv.writer(Utf8CsvOutput(file), lineterminator="\r\n")
        for row_number, values, day in snapshot_rows(columns, rows, event):
            if len(money) != len(columns):
                money = [monetary(name) for name in columns.values()]
            cells = [wire(v, m) for v, m in zip(values, money)]
            longest = max(longest, writer.writerow([row_number, day, *cells]))
            if audit:
                audit_row(audit_totals, day, [v for v, m in zip(values, money) if m])
            total += 1
            tick(total)
    return total, audit_totals, longest


def file_revision(stat):
    return stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns


def input_revisions(paths):
    return [(str(p), file_revision(os.stat(p))) for p in paths]


def check_batch_file(seen, index, fingerprint, total):
    # Only compare complete Excel files within this selection. Repeated
    # business rows and subsequent replays of a snapshot are legitimate.
    if not total:
        raise ValueError(f"第 {index} 份文件的首张工作表没有可导入的明细，请检查文件和表头后重新预检。")
    previous = seen.setdefault(fingerprint, index)
    if previous != index:
        raise ValueError(f"第 {index} 份与第 {previous} 份文件内容完全相同，请移除重复副本后重新预检。")


@contextmanager
def excel_rows(path, workdir, event):
    digest = hashlib.sha256()
    original = file_revision(os.stat(path))
    with open(path, "rb") as handle:
        before = file_revision(os.fstat(handle.fileno()))
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            cancelled(event)
            digest.update(block)
        handle.seek(0)
        try:
            with open_input(handle, workdir, event) as wb:
                if not wb.worksheets:
                    raise ValueError("没有可读取的工作表。")
                ws = wb.worksheets[0]
                # Read physical cells so incorrect worksheet dimensions or unlabelled
                # trailing columns cannot truncate an otherwise valid snapshot.
                with ws._get_source() as xml:
                    rows = worksheet_rows(ws, xml, event)
                    prefix = []
                    header = 1
                    labels = []
                    for pos, values in rows:
                        if pos == 1:
                            labels = values
                        if pos <= 30 and sum(v is not None and bool(str(v).strip()) for v in values) >= 2:
                            header, labels = pos, values
                            break
                        prefix.append((pos, values))
                        if pos >= 30:
                            break
                    columns = sheet_columns(labels)
                    remaining = chain(((p, v) for p, v in prefix if p > header), rows)
                    yield ws.title, len(wb.worksheets), header, digest.hexdigest(), columns, remaining
        except ValueError as exc:
            raise ValueError(f"{path}：{exc}") from exc
        if before != file_revision(os.fstat(handle.fileno())) or original != file_revision(os.stat(path)):
            raise ValueError(STALE_IMPORT)


def spool_excel(item, workdir, event, *, progress=None, label=""):
    index, path = item
    output = Path(workdir) / f"source-{index}.csv.gz"
    with excel_rows(path, workdir, event) as (sheet, _, _, fingerprint, columns, rows):
        total, _, longest = spool_rows(output, columns, rows, event, progress=progress, label=label)
    return output, str(Path(path).resolve()), sheet, fingerprint, columns, total, longest


class Warehouse:
    def __init__(self, path, *, read_only=False, must_exist=False, read_temp=None, compact=False):
        self.path = Path(path).resolve()
        self.lock = threading.RLock()
        new = not self.path.exists()
        if new and (must_exist or read_only):
            raise ValueError("拆分库不存在，请重新选择已有的 .duckdb 文件。")
        if not new:
            with self.path.open("rb") as file:
                header = file.read(16)
            if header.startswith(b"SQLite format 3"):
                raise ValueError("这是旧 SQLite 数据库，请使用“迁移旧 SQLite”。")
            if header[8:12] != b"DUCK":
                raise ValueError("无法识别客户数据库文件。")
        # A temporary lookup must not create, change or attach another database.
        config = {"enable_external_access": "false"} if read_only else {}
        if read_only and read_temp is not None:
            # DuckDB otherwise spills large sorts alongside the source database.
            config["temp_directory"] = str(Path(read_temp) / "sort")
        if read_only:
            self.db = duckdb.connect(str(self.path), read_only=True, config=config)
        else:
            # ATTACH accepts a row group size for this connection, including
            # existing databases. Only new files use smaller storage blocks:
            # each typed Excel column has multiple UNION member buffers.
            # The attached file is the sole writable persistent catalog.
            self.db = duckdb.connect(":memory:", config={"temp_directory": str(self.path) + ".tmp"})
        try:
            self.db.execute("SET threads=4")
            self.db.execute("SET preserve_insertion_order=false")
            if not read_only:
                # ATTACH requires a literal. Let DuckDB quote it, including
                # apostrophes and backslashes in Windows paths.
                name = duckdb.ConstantExpression(str(self.path))
                block_size = (", BLOCK_SIZE 32768" if compact else ", BLOCK_SIZE 65536") if new else ""
                self.db.execute(f"ATTACH {name} AS eqs_split (ROW_GROUP_SIZE 8192{block_size})")
                self.db.execute("USE eqs_split")
            if new:
                with self.transaction():
                    self.db.execute(DDL)
                    self.db.execute("INSERT INTO library_format VALUES (?)", [FORMAT])
            if self.db.execute("SELECT version FROM library_format").fetchall() != [(FORMAT,)]:
                raise ValueError("不支持的客户数据库版本")
        except Exception:
            self.db.close()
            raise

    @contextmanager
    def transaction(self, event=None):
        self.db.execute("BEGIN")
        try:
            yield
            # The last cancellation check, COMMIT and receipt form one
            # boundary with the worker's stdin listener. Once committed,
            # interrupts must never reach the following catalogue reads.
            with getattr(event, "commit_lock", nullcontext()):
                cancelled(event)
                self.db.execute("COMMIT")
                if event is not None:
                    event.committed = True
                    event.store = None
        except BaseException:
            # An interrupted query or failed COMMIT may have already aborted it.
            with suppress(duckdb.Error):
                self.db.execute("ROLLBACK")
            raise

    def interrupt(self):
        # DuckDB supports interrupt() from a different thread while execute() is active.
        self.db.interrupt()

    def close(self):
        with self.lock:
            self.db.close()

    def checkpoint(self):
        with self.lock:
            self.db.execute("CHECKPOINT")

    def fields(self):
        cols = self.db.execute("SELECT field_key, display_name FROM columns_catalog ORDER BY id").fetchall()
        return field_choices(dict(cols))

    def restore(self):
        with self.lock:
            last = self.db.execute("SELECT id FROM batches ORDER BY rowid DESC LIMIT 1").fetchone()
            return (last[0] if last else None), list(self.fields())

    def dates(self):
        with self.lock:
            return [
                str(day) for (day,) in self.db.execute("SELECT day FROM calendar ORDER BY day").fetchall()
            ]

    def prepare_columns(self, schemas, event):
        # DuckDB cannot reliably ALTER a table with transaction-local row
        # groups and then append more data. Finish all DDL before the first
        # insert, in first-seen order, including across legacy migration tasks.
        catalog = dict(self.db.execute("SELECT field_key,id FROM columns_catalog").fetchall())
        for columns in schemas:
            for key, display in columns.items():
                if key in catalog:
                    continue
                cancelled(event)
                i = len(catalog)
                self.db.execute("INSERT INTO columns_catalog VALUES (?,?,?)", [i, key, display])
                self.db.execute(f"ALTER TABLE details ADD COLUMN f{i} {CELL}")
                catalog[key] = i
        return catalog

    def load_file(self, batch, file, catalog):
        csv_path, source, sheet, fingerprint, columns, total, longest = file
        physical = [f"f{catalog[key]}" for key in columns]
        fid = self.db.execute("SELECT coalesce(max(id),0)+1 FROM sources").fetchone()[0]
        self.db.execute(
            "INSERT INTO sources VALUES (?,?,?,?,?,?)", [fid, batch, source, sheet, fingerprint, total]
        )
        if total:
            # Allocate for the widest *encoded* record, not 128 MiB per scanner
            # buffer. Round up to a 256 KiB boundary with room for a terminator.
            block = 256 * 1024
            buffer = (longest // block + 1) * block
            csv_schema = ",".join(
                ["'rownum':'BIGINT'", "'day':'DATE'"] + [f"'{c}':'VARCHAR'" for c in physical]
            )
            names = ",".join(["source_id", "source_row", "business_date", *physical])
            projection = ",".join(["?", "rownum", "day", *(decode_sql(c) for c in physical)])
            count = self.db.execute(
                f"""
                INSERT INTO details ({names}) SELECT {projection}
                FROM read_csv(?,columns={{{csv_schema}}},header=false,auto_detect=false,
                              delim=',',quote='"',escape='"',new_line='\\r\\n',nullstr='',null_padding=true,
                              parallel=false,max_line_size={buffer},buffer_size={buffer})
            """,
                [fid, str(csv_path)],
            ).fetchone()[0]
            if count != total:
                raise ValueError(f"{source} 入库行数不一致：{total} / {count}")
        return fid, physical

    def publish(self, batch, event):
        cancelled(event)
        # load_file appends directly inside this transaction. Monotonic source IDs
        # delimit its uncommitted rows, so replacement never needs a second copy
        # of every UNION column or a global sort of the new details.
        first_id, total = self.db.execute(
            "SELECT min(id),coalesce(sum(input_rows),0) FROM sources WHERE batch=?", [batch]
        ).fetchone()
        inserted = self.db.execute("SELECT count(*) FROM details WHERE source_id>=?", [first_id]).fetchone()[0]
        if inserted != total:
            raise ValueError(f"批次行数不一致：{inserted} / {total}")
        self.db.execute(
            """CREATE TEMP TABLE batch_days AS SELECT business_date AS day,count(*) AS n
               FROM details WHERE source_id>=? AND business_date IS NOT NULL GROUP BY 1""",
            [first_id],
        )
        overlap, replaced = self.db.execute(
            "SELECT count(*),coalesce(sum(row_count),0) FROM calendar JOIN batch_days USING(day)"
        ).fetchone()
        if overlap:
            deleted = self.db.execute(
                "DELETE FROM details WHERE source_id<? AND business_date IN (SELECT day FROM batch_days)",
                [first_id],
            ).fetchone()[0]
            if deleted != replaced:
                raise ValueError(f"覆盖前旧明细与日历行数不符：{deleted} / {replaced}")
        # Undated rows cannot identify a snapshot. Replay of the same file
        # replaces its own undated rows while unrelated files remain present.
        undated_replaced = self.db.execute(
            """
            DELETE FROM details WHERE business_date IS NULL AND source_id IN
            (SELECT old.id FROM sources old JOIN sources fresh USING(fingerprint)
             WHERE fresh.batch=? AND old.batch<>?)
        """,
            [batch, batch],
        ).fetchone()[0]
        self.db.execute("INSERT OR REPLACE INTO calendar SELECT day,n FROM batch_days")
        self.db.execute(
            "INSERT INTO batches VALUES (?,current_timestamp,?,?,?)", [batch, total, replaced, overlap]
        )
        dated = self.db.execute("SELECT coalesce(sum(n),0) FROM batch_days").fetchone()[0]
        self.db.execute("DROP TABLE batch_days")
        self.refresh_analysis_view()
        cancelled(event)
        return (
            f"导入 {total:,} 行，覆盖 {overlap} 个已有日期的 {replaced:,} 条旧明细。"
            f"本批无有效日期 {total - dated:,} 行，替换同一文件的无日期旧明细 {undated_replaced:,} 行。"
        )

    def refresh_analysis_view(self):
        catalog = dict(self.db.execute("SELECT field_key,id FROM columns_catalog").fetchall())
        projection = []
        for label, (_, key) in self.fields().items():
            alias = label.replace('"', '""')
            projection.append(f'f{catalog[key]} AS "{alias}"')
        if projection:
            self.db.execute(
                "CREATE OR REPLACE VIEW analysis_details AS SELECT " + ", ".join(projection) + " FROM details"
            )

    def import_revision(self, paths):
        last = self.db.execute("SELECT id FROM batches ORDER BY rowid DESC LIMIT 1").fetchone()
        return str(self.path), file_revision(self.path.stat()), last, input_revisions(paths)

    def import_stamp(self, paths, before, fingerprints):
        # Each request has a new worker. Bind the confirmation to this library,
        # its last committed batch and the ordered, full-file Excel digests.
        if self.import_revision(paths) != before:
            raise ValueError(STALE_IMPORT)
        return hashlib.sha256(json.dumps([before, fingerprints]).encode()).hexdigest()

    def preview_import(self, paths, workdir, progress, event):
        # DuckDB's read-only connection keeps TEMP objects private. Only date
        # counters enter this table, never cell values or customer names.
        with self.lock, interruptible(event):
            before = self.import_revision(paths)
            self.db.execute("CREATE OR REPLACE TEMP TABLE preview_counts(day DATE, n BIGINT)")
            counts = Counter()
            sheets, fingerprints, seen = [], [], {}

            def flush():
                if counts:
                    self.db.execute("INSERT INTO preview_counts SELECT unnest(?::DATE[]),unnest(?::BIGINT[])",
                                    [list(counts), list(counts.values())])
                    counts.clear()

            for index, path in enumerate(paths, 1):
                cancelled(event)
                label = f"文件 {index}/{len(paths)}"
                progress(f"正在读取{label} · 只读预检")
                tick = row_progress(progress, f"{label} 已预检")
                total = undated = 0
                with excel_rows(path, workdir, event) as (sheet, sheet_count, header, fingerprint, columns, rows):
                    for _, _, day in snapshot_rows(columns, rows, event):
                        total += 1
                        tick(total)
                        if day is None:
                            undated += 1
                        else:
                            counts[day] += 1
                            if len(counts) >= 4096:
                                flush()
                check_batch_file(seen, index, fingerprint, total)
                fingerprints.append(fingerprint)
                sheets.append(dict(sheet=sheet, sheetCount=sheet_count, headerRow=header, columns=len(columns),
                                   rows=total, undated=undated, hasDateFields={"年", "月", "日"} <= columns.keys()))
                progress(f"{label} 预检完成，{total:,} 行，无有效日期 {undated:,} 行")
            cancelled(event)
            flush()
            progress("正在核对已有业务日期和无日期明细")
            self.db.execute("""
                CREATE OR REPLACE TEMP TABLE preview_days AS
                SELECT day,coalesce(row_count,0) AS prior,incoming
                FROM (SELECT day,sum(n)::BIGINT AS incoming FROM preview_counts GROUP BY day)
                LEFT JOIN calendar USING(day)
            """)
            day_count, overlap, replaced, shrinking = self.db.execute("""
                SELECT count(*),count(*) FILTER (WHERE prior>0),coalesce(sum(prior),0),
                       count(*) FILTER (WHERE prior>incoming)
                FROM preview_days
            """).fetchone()
            days = self.db.execute("""
                SELECT day,prior,incoming FROM preview_days
                ORDER BY (prior>incoming) DESC,(prior>0) DESC,day LIMIT ?
            """, [PREVIEW_DAYS]).fetchall()
            # Replay replaces only the matching files' undated rows. Skip
            # scanning the detail columns for a previously unseen batch.
            undated_replaced = 0
            matches = "SELECT id FROM sources WHERE fingerprint IN (SELECT unnest(?::VARCHAR[]))"
            if self.db.execute(matches + " LIMIT 1", [fingerprints]).fetchone():
                undated_replaced = self.db.execute(
                    f"SELECT count(*) FROM details WHERE business_date IS NULL AND source_id IN ({matches})",
                    [fingerprints],
                ).fetchone()[0]
            cancelled(event)
            return dict(sheets=sheets, rows=sum(s["rows"] for s in sheets), dayCount=day_count,
                        overlapDays=overlap, replacedRows=replaced, shrinkingDays=shrinking,
                        undated=sum(s["undated"] for s in sheets), undatedReplaced=undated_replaced,
                        days=[dict(date=str(day), oldRows=prior, newRows=incoming) for day, prior, incoming in days],
                        stamp=self.import_stamp(paths, before, fingerprints))

    def import_files(self, paths, progress=None, cancel_event=None, *, stamp=None):
        if not paths:
            raise ValueError("请选择 Excel 文件")
        with (
            self.lock,
            interruptible(cancel_event),
            tempfile.TemporaryDirectory(prefix=".split-import-", dir=self.path.parent) as tmp,
        ):
            before = self.import_revision(paths) if stamp is not None else None
            files, seen = [], {}
            for index, path in enumerate(paths):
                cancelled(cancel_event)
                label = f"文件 {index + 1}/{len(paths)}"
                if progress:
                    progress(f"正在读取{label}")
                file = spool_excel((index, path), tmp, cancel_event, progress=progress, label=label)
                check_batch_file(seen, index + 1, file[3], file[5])
                shape = f"{file[5]:,} 行、{len(file[4]):,} 列"
                files.append((file, label, shape))
                if progress:
                    progress(f"{label} 解析完成，{shape}")
            cancelled(cancel_event)
            with self.transaction(cancel_event):
                if stamp is not None:
                    fingerprints = [item[0][3] for item in files]
                    if stamp != self.import_stamp(paths, before, fingerprints):
                        raise ValueError(STALE_IMPORT)
                batch = uuid.uuid4().hex
                catalog = self.prepare_columns((item[0][4] for item in files), cancel_event)
                for file, label, shape in files:
                    cancelled(cancel_event)
                    if progress:
                        progress(f"{label} 正在写入 {shape}")
                    cancelled(cancel_event)
                    self.load_file(batch, file, catalog)
                    file[0].unlink()
                    if progress:
                        progress(f"已读取{label}，{shape} 已写入，等待提交")
                if before is not None and input_revisions(paths) != before[-1]:
                    raise ValueError(STALE_IMPORT)
                message = self.publish(batch, cancel_event)
                fields = list(self.fields())
            if progress:
                progress(message)
            return batch, fields

    def migrate_sqlite(self, path, progress=None, cancel_event=None):
        uri = Path(path).resolve().as_uri() + "?mode=ro"
        with (
            self.lock,
            interruptible(cancel_event),
            closing(sqlite3.connect(uri, uri=True)) as old,
            self.transaction(cancel_event),
            tempfile.TemporaryDirectory(dir=self.path.parent) as tmp,
            localcontext() as ctx,
        ):
            # All finite binary64 exponents, plus headroom for summing up
            # to BIGINT rows. A loss of precision must fail the transaction.
            ctx.prec = 660
            ctx.traps[Inexact] = True
            if cancel_event is not None:
                old.set_progress_handler(cancel_event.is_set, 10000)
            old.execute("BEGIN")
            tasks = old.execute(
                "SELECT task_id FROM import_task WHERE status='READY' ORDER BY created_at,rowid"
            ).fetchall()
            migrated = {t for (t,) in self.db.execute("SELECT task FROM migrated_tasks").fetchall()}
            pending = [t for (t,) in tasks if t not in migrated]
            if pending and self.db.execute("SELECT count(*) FROM batches").fetchone()[0]:
                raise ValueError("请将旧 SQLite 迁入新建空库，以免旧快照覆盖已有日期。")

            def legacy_columns(task):
                return dict(
                    old.execute(
                        "SELECT normalized_name,display_name FROM source_column WHERE task_id=? ORDER BY rowid",
                        (task,),
                    )
                )

            def legacy_schemas():
                for task in pending:
                    cancelled(cancel_event)
                    if old.execute("SELECT 1 FROM staging_row WHERE task_id=? LIMIT 1", (task,)).fetchone():
                        yield sheet_columns(legacy_columns(task).values())

            catalog = self.prepare_columns(legacy_schemas(), cancel_event)
            for task in pending:
                cancelled(cancel_event)
                batch = uuid.uuid4().hex
                columns = legacy_columns(task)
                keys = list(columns)
                # Legacy duplicate keys used physical positions; new Excel imports use occurrence.
                converted = sheet_columns(columns.values())
                files = {
                    fid: (p, s)
                    for fid, p, s in old.execute(
                        "SELECT file_id,file_path,sheet_name FROM source_file WHERE task_id=?", (task,)
                    )
                }
                # Sort just the narrow legacy keys. LIMIT -1 prevents SQLite
                # flattening this into a sort carrying every raw JSON payload.
                rows = old.execute(
                    """SELECT src.file_id,src.source_row,body.raw_json
                       FROM (SELECT file_id,source_row,row_id FROM staging_row WHERE task_id=?
                             ORDER BY file_id,source_row,row_id LIMIT -1) AS src
                       CROSS JOIN staging_row AS body ON src.row_id=body.row_id
                       ORDER BY src.file_id,src.source_row,src.row_id""",
                    (task,),
                )
                verified = 0
                for index, (fid, group) in enumerate(groupby(rows, lambda row: row[0]), 1):
                    cancelled(cancel_event)
                    source, sheet = files[fid]
                    label = f"旧批次文件 {index}/{len(files)}"
                    if progress:
                        progress(f"正在读取{label}")
                    spool = Path(tmp) / "migration.csv.gz"

                    def values():
                        for _, pos, raw in group:
                            row = json.loads(raw)
                            unknown = row.keys() - columns.keys()
                            if unknown:
                                raise ValueError(f"{source} 第 {pos} 行包含旧字段目录中不存在的列：{sorted(unknown)}")
                            yield pos, [row.get(k) for k in keys]

                    total, audit, longest = spool_rows(spool, converted, values(), cancel_event, audit=True,
                                                       progress=progress, label=label)
                    if progress:
                        progress(f"{label} 解析完成，正在写入 {total:,} 行、{len(converted):,} 列")
                    cancelled(cancel_event)
                    # Old caches do not contain an Excel file hash. Keep undated
                    # rows from each legacy source independently; migrated_tasks guards replays.
                    fingerprint = f"sqlite:{task}:{fid}"
                    file_id, physical = self.load_file(
                        batch, (spool, source, sheet, fingerprint, converted, total, longest), catalog
                    )
                    verify_migration(self.db, file_id, physical, converted, audit, task, source, cancel_event)
                    verified += total
                original = old.execute(
                    "SELECT count(*) FROM staging_row WHERE task_id=?", (task,)
                ).fetchone()[0]
                if verified != original:
                    raise ValueError(f"旧批次 {task} 对账失败：{original} / {verified}")
                message = self.publish(batch, cancel_event)
                self.db.execute("INSERT INTO migrated_tasks VALUES (?)", [task])
                if progress:
                    progress(f"旧批次 {task} 行数与分月金额核对通过。{message}")
                cancelled(cancel_event)
            return self.restore()

    def export_query(self, selected, customer, region, rules, start, end, names, today, *, grouped=False,
                     packed=False, windowed=False):
        columns = dict(self.db.execute("SELECT field_key,id FROM columns_catalog").fetchall())
        choices = self.fields()

        def column(label):
            return f"f{columns[choices[label][1]]}"

        self.db.execute("CREATE OR REPLACE TEMP TABLE region_map(k VARCHAR, region VARCHAR)")
        mapping = core.region_mapping(rules) if region else {}
        folders = {"未分区": ("未分区", "默认未分区")}
        for index, rule in enumerate(rules, 1):
            area = str(rule.get("name") or rule.get("code") or "未分区")
            if region:
                # Distinct logical groups must never share a delivery directory
                # after Windows name cleanup, truncation or case folding.
                folder = core.safe_filename(area, "未分区").casefold()
                previous, label = folders.setdefault(folder, (area, f"第 {index} 项"))
                if previous != area:
                    raise ValueError(f"分区规则第 {index} 项与{label}在 Windows 下会生成同名目录，请修改分区名称后重新预览。")
        if mapping:
            self.db.executemany("INSERT INTO region_map VALUES (?,?)", list(mapping.items()))

        def text_value(label):
            c = column(label)
            return f"""CASE union_tag({c}) WHEN 's' THEN union_extract({c},'s')
                WHEN 'b' THEN CASE union_extract({c},'b') WHEN true THEN 'True' WHEN false THEN 'False' END
                WHEN 'm' THEN rtrim(rtrim(union_extract({c},'m')::VARCHAR,'0'),'.')
                WHEN 'i' THEN union_extract({c},'i')::VARCHAR
                WHEN 'n' THEN CASE WHEN union_extract({c},'n')=0 THEN '0'
                                  ELSE union_extract({c},'n')::VARCHAR END END"""

        spaces = r"[\s\p{Z}\x1c-\x1f\x{0085}]"

        def normalized(expr):
            return f"lower(regexp_replace({expr},'{spaces}+','','g'))"

        # Preserve the exact customer text for selection, grouping and file
        # ownership. A genuinely missing/blank customer remains SQL NULL.
        name_expr = f"nullif(regexp_replace({text_value(customer)},'^{spaces}+$',''),'')"
        region_expr = normalized(f"coalesce({text_value(region)},'')") if region else "NULL::VARCHAR"
        params = []
        filters = []
        if start:
            first, last = sorted([date.fromisoformat(start), date.fromisoformat(end or start)])
            filters.append("business_date BETWEEN ? AND ?")
            params.extend([first, last])
            folder = first.isoformat() if first == last else f"{first}至{last}"
        else:
            folder = None
        if names:
            filters.append(name_expr + " IN (SELECT unnest(?))")
            params.append(names)
        where = " WHERE " + " AND ".join(filters) if filters else ""
        # Preview uses the exact export predicates and grouping expressions,
        # without sorting the full projected detail rows or reading unused fields.
        # A wide sort otherwise carries five physical child vectors for every
        # UNION column. Sort only the active member plus its tag. NULL remains
        # NULL and e.g. 's001' cannot be mistaken for the integer 1.
        def project(col):
            return pack_sql(col) if packed else col

        projection = "count(*) AS n" if grouped else ", ".join(project(column(label)) for label in selected)
        tail = "GROUP BY 1,2,3" if grouped else "ORDER BY folder,area,customer_name,source_id,source_row"
        if windowed:
            projection += ", source_id, source_row"
            tail = ""
        query = f"""
            SELECT {("?" if folder else "coalesce(business_date::VARCHAR,?)")} AS folder,
                   coalesce(mapping.region,'未分区') AS area, {name_expr} AS customer_name, {projection}
            FROM details LEFT JOIN region_map mapping ON {region_expr}=mapping.k
            {where} {tail}
        """
        return query, [folder or today, *params], [choices[label][0] for label in selected]

    def export(self, output, selected, customer, region, rules, start, end, names, progress=None, event=None,
               *, on_saved=None):
        with self.lock, interruptible(event):
            cancelled(event)
            today = date.today().isoformat()
            packed = len(selected) >= WIDE_EXPORT_COLUMNS
            size = self.db.execute("SELECT count(*) FROM details").fetchone()[0]
            if progress and size > row_budget(len(selected)):
                progress(f"按日期和客户分批读取 · 每批最多 {row_budget(len(selected)):,} 行")
            query, params, headers = self.export_query(
                selected, customer, region, rules, start, end, names, today, packed=packed, windowed=True
            )
            # Grab paths before opening the streaming detail cursor. Include
            # earlier imports even after a newer batch replaced their rows.
            sources = core.source_paths(self.db.execute("SELECT DISTINCT path FROM sources").fetchall())
            tick = row_progress(progress, "已写入待交付工作簿")

            def records():
                # The driver buffers vectors internally. Never hold two 8192-row
                # Python batches (over five million objects for 320 columns).
                for row in ordered_rows(self.db, query, params, len(selected), size,
                                        lambda: cancelled(event), grouped=True):
                    cancelled(event)
                    yield row

            root = Path(output)
            root.mkdir(parents=True, exist_ok=True)
            total = files = groups = 0
            stamp = datetime.now().strftime("%Y%m%d-%H%M%S")
            manifest = root / f"导出清单-{stamp}-{uuid.uuid4().hex[:8]}.csv"
            pending = manifest.with_suffix(".tmp")
            workbook = sheet = report = None
            try:
                report = pending.open("x", newline="", encoding="utf-8-sig")
                writer = csv.writer(report)
                writer.writerow(["相对路径", "明细行数"])
                previous = None
                for key, rows in groupby(records(), lambda row: row[:3]):
                    order = (*key[:2], key[2] is None, key[2] or "")
                    if previous is not None and order <= previous:
                        raise ValueError("客户分组顺序异常，已停止导出，避免重复覆盖工作簿。")
                    previous = order
                    groups += 1
                    folder, area, _ = key
                    directory = root / core.safe_filename(folder, today) / core.safe_filename(area, "未分区")
                    directory.mkdir(parents=True, exist_ok=True)
                    part = 0
                    count = 0

                    def save():
                        nonlocal files
                        cancelled(event)
                        path = core.save_group_workbook(workbook, directory, key, part, sources=sources)
                        if on_saved:
                            on_saved(path, count)
                        writer.writerow([str(path.relative_to(root)), count])
                        files += 1
                        if progress and not on_saved:
                            progress(f"已生成 {path}")

                    for row in rows:
                        if count == core.MAX_DATA_ROWS:
                            save()
                            workbook = None
                            count = 0
                        if not count:
                            part += 1
                            workbook = Workbook(write_only=True)
                            sheet = workbook.create_sheet("数据")
                            sheet.freeze_panes = "A2"
                            sheet.append(excel_cells(sheet, headers))
                        cells = map(unpack_cell, row[3:]) if packed else row[3:]
                        sheet.append(excel_cells(sheet, cells))
                        count += 1
                        total += 1
                        tick(total)
                    save()
                    workbook = None
                cancelled(event)
                report.close()
                pending.replace(manifest)
            finally:
                if report is not None:
                    report.close()
                pending.unlink(missing_ok=True)
                if workbook is not None:
                    if sheet is not None and not sheet.closed:
                        sheet.close()
                    writer = getattr(sheet, "_writer", None)
                    if writer and Path(writer.out).exists():
                        writer.cleanup()
                    workbook.close()
            return {"rows": total, "files": files, "groups": groups, "manifest": manifest}

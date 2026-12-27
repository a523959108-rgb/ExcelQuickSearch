"""One local split operation per process. The query viewer has no write path."""
from __future__ import annotations

import csv
import hashlib
import json
import os
import sqlite3
import stat
import sys
import tempfile
import threading
import uuid
from contextlib import closing, nullcontext
from datetime import date, datetime
from pathlib import Path

import duckdb
import core
from ordered import detail_page, ordered_rows
from warehouse import WIDE_EXPORT_COLUMNS, Warehouse, cancelled, file_revision
from compact import copy_to_compact, verify_compact

PLAN = {"db", "selected", "customer", "region", "regionConfig", "start", "end", "names", "output"}
SOURCE_BYTES = 2 * 1024 * 1024
EXCEL_JOBS = {"import", "import_preview", "import_checked"}
REQUESTS = {
    "config": {"customerConfig", "regionConfig"},
    "create": {"db"},
    "info": {"db"},
    "checkpoint": {"db"},
    "compact_copy": {"db", "path"},
    "import": {"db", "files"},
    "import_preview": {"db", "files"},
    "import_checked": {"db", "files", "stamp"},
    "migrate": {"db", "path"},
    "preview": PLAN,
    "export": PLAN | {"stamp"},
    "lookup": {"db", "q", "field", "offset", "limit"},
    "query_source": {"db"},
}


def validate(op, args):
    # No operation accepts row payloads, a search index or a working directory.
    if op not in REQUESTS or not isinstance(args, dict):
        raise ValueError("拆分请求类型或参数不正确，请重试。")
    fields = REQUESTS[op]
    if op in {"preview", "export"}:
        fields = fields | ({"separate", "fieldKeys"} & args.keys())
    if args.keys() != fields:
        raise ValueError("拆分请求类型或参数不正确，请重试。")
    for key, value in args.items():
        if key in ("files", "names", "selected"):
            if not isinstance(value, list) or any(not isinstance(v, str) or not v.strip() for v in value):
                raise ValueError("文件、客户或列清单中有无效项目。")
        elif key in ("offset", "limit"):
            if type(value) is not int or not 0 <= value < 2**63 or key == "limit" and not 1 <= value <= 200:
                raise ValueError("查询页码不正确，每页最多 200 行。")
        elif key == "separate":
            if type(value) is not bool:
                raise ValueError("请重新选择交付目录方式。")
        elif key == "fieldKeys":
            if type(value) is not bool:
                raise ValueError("请重新选择拆分字段。")
        elif not isinstance(value, str):
            raise ValueError("请求中有无效字段。")
    if "db" in args and not args["db"].strip():
        raise ValueError("请先选择拆分库。")
    if op == "import_checked" and len(args["stamp"]) != 64:
        raise ValueError("请重新预检后再导入。")


def read_rules(path):
    if not path:
        return []
    if not Path(path).is_file():
        raise ValueError("分区配置文件不存在，请重新选择。")
    return core.load_region_rules(path)


def create(path, populate=None):
    if path.suffix.lower() != ".duckdb":
        raise ValueError("新建拆分库请使用 .duckdb 后缀。")

    def unavailable():
        return any(os.path.lexists(str(path) + suffix) for suffix in ("", ".wal", ".tmp"))

    if unavailable():
        raise ValueError("文件已存在，请用「打开库」或更换文件名。")
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        source = Path(tmp) / "new.duckdb"
        if populate is None:
            with closing(Warehouse(source)):
                pass
        else:
            populate(source)
        if unavailable():
            raise ValueError("文件已存在，请更换副本文件名。")
        # Publish only a complete, closed DuckDB file. Windows rename and POSIX
        # hard link both fail if a second creator already claimed this name.
        if os.name == "nt":
            source.rename(path)
        else:
            os.link(source, path)


def info(store, message):
    rows, batches = store.db.execute("SELECT count(*), (SELECT count(*) FROM batches) FROM details").fetchone()
    block = store.db.execute("SELECT block_size FROM pragma_database_size() "
                             "WHERE database_name=current_database()").fetchone()[0]
    fields = store.fields()
    return dict(fields=list(fields), fieldKeys=[key for _, key in fields.values()], dates=store.dates(), rows=rows,
                bytes=store.path.stat().st_size, batches=batches, blockBytes=block, message=message)


def physical_columns(store):
    fields = store.fields()
    # Never splice a user-provided field name into SQL. The physical column
    # numbers come from the original splitter's columns_catalog INTEGER keys.
    ids = dict(store.db.execute("SELECT field_key,id FROM columns_catalog").fetchall())
    return {label: f"f{int(ids[key])}" for label, (_, key) in fields.items()}


def source_sizes(physical):
    # Read byte lengths of the STRING arms only, before turning the full
    # UNION rows into JSON. Keep expression depth logarithmic for wide books.
    parts = [f"coalesce(strlen({col}.s),0)" for col in physical.values()]
    while len(parts) > 1:
        parts = ["(" + "+".join(parts[i:i+16]) + ")" for i in range(0, len(parts), 16)]
    return f"SELECT source_id,source_row,{parts[0]} AS raw_bytes FROM details"


def display_columns(physical):
    def display(col):
        # Fast paths for text / BIGINT. m is always DECIMAL(38,12): strip
        # fractional padding up to the dot, never zeros from the integer.
        # Preserve DuckDB's display of booleans, doubles and typed NULLs.
        return (f"coalesce({col}.s,{col}.i::VARCHAR,"
                f"rtrim(rtrim({col}.m::VARCHAR,'0'),'.'),{col}::VARCHAR,'')")

    return {label: display(col) for label, col in physical.items()}


def display_row(row):
    return ["" if v is None else str(v) for v in row]


def lookup(store, args, event=None):
    columns = display_columns(physical_columns(store))
    if not columns:
        return dict(fields=[], rows=[], total=0)
    field = args["field"]
    if field and field not in columns:
        raise ValueError("所选字段已变化，请刷新拆分库。")
    conditions = ""
    params = []
    if args["q"]:
        search = [columns[field]] if field else list(columns.values())
        tests = [f"contains(lower({col}),lower($1))" for col in search]
        conditions = " WHERE " + " OR ".join(tests)
        params = [args["q"]]
    total = store.db.execute("SELECT count(*) FROM details" + conditions, params).fetchone()[0]
    rows = []
    if total > args["offset"]:
        cols = ",".join(columns.values())
        records = detail_page(store.db, cols, conditions, params, args["offset"], args["limit"],
                              lambda: cancelled(event))
        rows = [display_row(row) for row in records]
    return dict(fields=list(columns), rows=rows, total=total)


def query_source(store, event, emit):
    """Stream the current committed detail rows to the parent over its private pipe."""
    physical = physical_columns(store)
    columns = display_columns(physical)
    total = store.db.execute("SELECT count(*) FROM details").fetchone()[0]
    if not columns or not total:
        raise ValueError("拆分库暂无可查询的明细，请先在拆分工作台导入数据。")
    header = encode({"source": {"headers": list(columns), "total": total}}) + b"\n"
    if len(header) > SOURCE_BYTES:
        raise ValueError("拆分库表头过长，无法加载为查询数据源。")
    emit(header)
    cancelled(event)

    # Serialize the string vector once, in DuckDB. Fetching one Python object
    # per cell and encoding it again costs a billion conversions on a 100x10M
    # sheet. Keep the *original* width for the sort budget, not one JSON column.
    cols = ",".join(columns.values())
    query = f"SELECT to_json(list_value({cols})),source_id,source_row FROM details"
    prefix, suffix = b'{"chunk":[', b']}\n'
    budget = SOURCE_BYTES - len(prefix) - len(suffix)
    chunk = []
    size = count = 0
    for row in ordered_rows(store.db, query, [], len(columns), total, lambda: cancelled(event),
                            sizes=source_sizes(physical)):
        cancelled(event)
        data = row[0].encode("utf-8")
        if len(data) > budget:
            raise ValueError(f"拆分库第 {count + 1} 条明细过长，无法加载为查询数据源。")
        if chunk and (len(chunk) == 256 or size + 1 + len(data) > budget):
            emit(prefix + b",".join(chunk) + suffix)
            cancelled(event)
            chunk = []
            size = 0
        size += len(data) + bool(chunk)
        chunk.append(data)
        count += 1
    if chunk:
        emit(prefix + b",".join(chunk) + suffix)
    cancelled(event)
    if count != total:
        raise ValueError("拆分库明细数量发生变化，请重新加载。")
    return {"rows": count}


def revision(store, args, rules, today):
    # Include both a file revision and the latest committed snapshot. The
    # original splitter may have opened the same database since preview.
    stat = store.path.stat()
    last_batch, _ = store.restore()
    data = [stat.st_ino, stat.st_size, stat.st_mtime_ns, last_batch, rules, today,
            {k: args[k] for k in PLAN}]
    if args.get("separate"):
        data.append("separate")
    if args.get("fieldKeys"):
        data.append("fieldKeys")
    return hashlib.sha256(json.dumps(data, sort_keys=True, ensure_ascii=True).encode()).hexdigest()


INVALID_BATCH = "待交付工作簿或清单缺失、被修改或与本批不一致，本批未发布，请重新导出。"


def verify_delivery(root, result, saved, event):
    """Check the manifest and file identities without decompressing any worksheets."""
    manifest = result["manifest"]
    if not result["rows"] or result["files"] != len(saved):
        raise ValueError(INVALID_BATCH)

    def fail(_=None):
        raise ValueError(INVALID_BATCH) from None

    try:
        total = 0
        initial = manifest.lstat()
        if not stat.S_ISREG(initial.st_mode):
            fail()
        with manifest.open(encoding="utf-8-sig", newline="") as report:
            reader = csv.reader(report, strict=True)
            if next(reader, None) != ["相对路径", "明细行数"]:
                fail()
            for name, (rows, _) in saved.items():
                cancelled(event)
                if next(reader, None) != [name, str(rows)]:
                    fail()
                total += rows
            if next(reader, None) is not None or total != result["rows"]:
                fail()
        # Scan only our private directory. Extra files are as dangerous as
        # missing ones when the user sends an entire delivery folder.
        for directory, dirs, files in os.walk(root, onerror=fail):
            cancelled(event)
            for name in dirs:
                child = Path(directory) / name
                if child.is_symlink() or (os.name == "nt" and child.is_junction()):
                    fail()
            for name in files:
                cancelled(event)
                path = Path(directory) / name
                if path == manifest:
                    continue
                expected = saved.pop(str(path.relative_to(root)), None)
                actual = path.lstat()
                if not expected or not stat.S_ISREG(actual.st_mode) or file_revision(actual) != expected[1]:
                    fail()
        if saved or file_revision(initial) != file_revision(manifest.lstat()):
            fail()
    except (OSError, csv.Error, UnicodeError):
        fail()


def deliver_batch(store, output, options, progress, event):
    """Publish a complete batch with one same-volume directory rename."""
    root = Path(output)
    root.mkdir(parents=True, exist_ok=True)
    saved = {}

    def record(path, rows):
        name = str(path.relative_to(staging))
        try:
            current = path.lstat()
        except OSError:
            raise ValueError(INVALID_BATCH) from None
        if name in saved or not stat.S_ISREG(current.st_mode) or not current.st_size:
            raise ValueError(INVALID_BATCH)
        saved[name] = rows, file_revision(current)
        progress(f"已生成 {len(saved):,} 份待交付工作簿，整批完成后发布")

    # Cleanup belongs only to this job's private staging directory. Never
    # glob the chosen output directory, even on cancellation or a failed rename.
    with tempfile.TemporaryDirectory(prefix=".未完成-请勿交付-", dir=root) as tmp:
        staging = Path(tmp)
        result = store.export(staging, *options, progress=progress, event=event, on_saved=record)
        verify_delivery(staging, result, saved, event)
        folder = root / f"交付-{datetime.now():%Y%m%d-%H%M%S}-{uuid.uuid4().hex[:8]}"
        if folder.exists():
            raise FileExistsError("同名交付目录已存在，请重新导出。")
        cancelled(event)
        staging.rename(folder)
    return dict(rows=result["rows"], files=result["files"], output=str(folder),
                manifest=str(folder / result["manifest"].name))


def plan(store, op, args, progress, event):
    selected, customer, region = args["selected"], args["customer"], args["region"]
    fields = store.fields()
    # New clients retain catalog keys across imports. Only legacy plans use
    # display labels. Never reinterpret a missing key as a similarly named label.
    if args.get("fieldKeys"):
        labels = {key: label for label, (_, key) in fields.items()}
        try:
            selected = [labels[key] for key in selected]
            customer = labels[customer]
            region = labels[region] if region else ""
        except KeyError:
            raise ValueError("拆分字段已变化，请刷新后重新选择字段并预览。") from None
    if not selected or len(set(selected)) != len(selected) or any(
        f not in fields for f in (selected + [customer] + ([region] if region else []))
    ):
        raise ValueError("请检查拆分字段和导出列，刷新后重新预览。")
    if bool(args["start"]) != bool(args["end"]):
        raise ValueError("请同时选择起止日期，或清空日期筛选。")
    if not args["output"].strip():
        raise ValueError("请选择输出目录。")
    rules = read_rules(args["regionConfig"])
    today = date.today().isoformat()
    options = (selected, customer, region, rules, args["start"], args["end"], args["names"])
    stamp = revision(store, args, rules, today)
    if op == "export":
        if args["stamp"] != stamp:
            raise ValueError("拆分库、导出条件或分区规则已变化，请重新预览。")
        if len(selected) >= WIDE_EXPORT_COLUMNS:
            store.db.execute("SET threads=1")
            progress(f"正在整理 {len(selected):,} 列待交付数据 · 单线程低内存排序")
        if args.get("separate"):
            return deliver_batch(store, args["output"], options, progress, event)
        result = store.export(args["output"], *options, progress=progress, event=event)
        return dict(rows=result["rows"], files=result["files"], manifest=str(result["manifest"]))
    query, params, _ = store.export_query(*options, today, grouped=True)
    groups = store.db.execute(
        f"""SELECT folder,area,customer_name,n,sum(n) OVER (),
                   sum((n-1)//{core.MAX_DATA_ROWS}+1) OVER (),
                   count(*) OVER (), max(n) OVER (),
                   count(*) FILTER (WHERE n>{core.MAX_DATA_ROWS}) OVER ()
            FROM ({query}) ORDER BY folder,area,customer_name LIMIT 100""", params
    ).fetchall()
    # A generated label gains asterisks only when a real header has taken
    # that spelling. Report conflicts from the live catalog, even after a
    # restart or when an external import happened before this preview.
    chosen = {*selected, customer, region}
    literals = {core.normalize_field(label): label for label, (source, _) in fields.items() if source == label}
    conflicts = []
    for label, (source, _) in fields.items():
        if source == label:
            continue
        # Successive imports may have taken both the original alias and
        # its starred variant. Show the actual spelling of a selected one.
        candidate = label
        while candidate.endswith("*"):
            candidate = candidate[:-1]
            alias = literals.get(core.normalize_field(candidate))
            if alias and (label in chosen or alias in chosen):
                conflicts.append(dict(source=source, label=label, alias=alias))
                break
    return dict(rows=groups[0][4] if groups else 0, files=groups[0][5] if groups else 0,
                groupCount=groups[0][6] if groups else 0, largestGroupRows=groups[0][7] if groups else 0,
                multipartGroups=groups[0][8] if groups else 0, maxDataRows=core.MAX_DATA_ROWS,
                groups=[dict(date=d, region=r, customer=c, rows=n) for d, r, c, n, *_ in groups],
                conflicts=conflicts, stamp=stamp)


def available_memory_mib():
    """Physical memory available to Windows when this job starts, not RAM installed."""
    if os.name != "nt":
        return None
    import ctypes

    class MemoryStatus(ctypes.Structure):
        _fields_ = [("length", ctypes.c_uint32), ("load", ctypes.c_uint32),
                    ("total_phys", ctypes.c_uint64), ("avail_phys", ctypes.c_uint64),
                    ("total_page", ctypes.c_uint64), ("avail_page", ctypes.c_uint64),
                    ("total_virtual", ctypes.c_uint64), ("avail_virtual", ctypes.c_uint64),
                    ("avail_extended", ctypes.c_uint64)]

    status = MemoryStatus()
    status.length = ctypes.sizeof(status)
    try:
        if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
            return status.avail_phys // (1024 * 1024)
    except (AttributeError, OSError):
        pass
    return None


def import_budget_mib(available):
    # DuckDB controls its buffer manager only. Keep headroom for the Excel
    # parser, non-buffer allocations, query workbench and other applications.
    return 1024 if available is None else max(512, min(2048, available // 3))


def configure_job(db, op, progress):
    if op in {"query_source", "preview", "export", "lookup"}:
        budget = min(1024, import_budget_mib(available_memory_mib()))
        db.execute(f"SET memory_limit='{budget}MiB'")
        if op in {"lookup", "query_source"}:
            db.execute("SET threads=1")
        return
    if op not in EXCEL_JOBS and op not in {"migrate", "compact_copy"}:
        db.execute("SET memory_limit='1GiB'")
        return
    budget = import_budget_mib(available_memory_mib())
    db.execute("SET threads=1")
    db.execute("SET write_buffer_row_group_count=1")
    db.execute(f"SET memory_limit='{budget}MiB'")
    if op == "compact_copy":
        progress(f"只读原库 · 单线程另存 · DuckDB 缓冲预算 {budget} MiB")
        return
    stage = "单线程只读预检" if op == "import_preview" else "单线程写入"
    progress(f"逐份处理 · {stage} · DuckDB 缓冲预算 {budget} MiB")


def dispatch(op, args, progress=lambda message: None, event=None, *, emit=None):
    validate(op, args)
    cancelled(event)
    if op == "config":
        customers = args["customerConfig"]
        if customers and not Path(customers).is_file():
            raise ValueError("预设客户配置文件不存在，请重新选择。")
        rules = read_rules(args["regionConfig"])
        names = core.load_customer_names(customers) if customers else []
        return dict(customers=names, customerStamp=hashlib.sha256(encode(names)).hexdigest(),
                    regions=[str(r.get("name") or r.get("code") or "未分区") for r in rules])
    db = Path(args["db"]).resolve()
    if op == "compact_copy":
        target = Path(args["path"])
        if not db.is_file() or db.suffix.lower() != ".duckdb":
            raise ValueError("请重新打开要另存的拆分库。")
        if not target.is_absolute() or target.resolve() == db:
            raise ValueError("请选择新的副本位置，不能覆盖当前拆分库。")
        result = None

        def populate(tmp):
            nonlocal result
            with closing(Warehouse(tmp, compact=True)) as dest:
                configure_job(dest.db, op, progress)
                checks = copy_to_compact(db, dest, progress, event)
            progress("正在重新打开副本，校验明细和批次…")
            with closing(Warehouse(tmp, read_only=True, read_temp=tmp.parent)) as check:
                configure_job(check.db, op, lambda _: None)
                verify_compact(check, checks, event)
                result = info(check, "低内存副本已校验，原拆分库未更改。")
                if result["blockBytes"] != 32768:
                    raise ValueError("副本存储格式校验失败，未生成文件。")
            cancelled(event)

        create(target, populate)
        return result
    if op == "create":
        create(db)
    readonly = op not in {"import", "import_checked", "migrate", "checkpoint"}
    scratch = (tempfile.TemporaryDirectory(prefix="eqs-source-")
               if op in {"query_source", "import_preview", "export", "lookup", "preview"} else nullcontext())
    with scratch as tmp, closing(Warehouse(db, read_only=readonly, must_exist=True, read_temp=tmp)) as store:
        configure_job(store.db, op, progress)
        if event is not None:
            event.store = store
        try:
            cancelled(event)
            if op == "lookup":
                return lookup(store, args, event)
            if op == "query_source":
                return query_source(store, event, emit or write_line)
            if op in {"preview", "export"}:
                return plan(store, op, args, progress, event)
            message = ""
            if op in EXCEL_JOBS:
                files = [Path(item).resolve() for item in args["files"]]
                if not files or len(set(files)) != len(files) or any(
                    p.suffix.lower() not in {".xlsx", ".xlsm"} or not p.is_file() or p.name.startswith("~$")
                    for p in files
                ):
                    raise ValueError("请明确选取本批次 Excel 文件，不能包含重复、缺失或临时文件。")
                if op == "import_preview":
                    return store.preview_import(files, tmp, progress, event)

                def report(text):
                    nonlocal message
                    message = text
                    progress(text)

                if op == "import_checked":
                    store.import_files(files, report, event, stamp=args["stamp"])
                else:
                    store.import_files(files, report, event)
            elif op == "migrate":
                try:
                    store.migrate_sqlite(args["path"], progress, event)
                except sqlite3.DatabaseError as exc:
                    raise ValueError("无法读取旧拆分库，请选择原拆分工具的 SQLite 数据库。") from exc
                message = "已核对旧拆分库中的成功批次。"
            elif op == "checkpoint":
                store.checkpoint()
                message = "已整理日志。"
        finally:
            if event is not None:
                event.store = None
        result = info(store, message)
        if getattr(event, "committed", False) and event.is_set():
            result["lateCancel"] = True
        return result


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")


def write_line(line):
    sys.stdout.buffer.write(line)
    sys.stdout.buffer.flush()


def send(value):
    write_line(encode(value) + b"\n")


class JobEvent(threading.Event):
    """One worker, one request. Only interrupt a job before its commit."""

    def __init__(self):
        super().__init__()
        self.store = None
        self.committed = False
        self.commit_lock = threading.Lock()

    def request_stop(self):
        with self.commit_lock:
            self.set()
            if not self.committed and self.store is not None:
                try:
                    self.store.interrupt()
                except duckdb.Error:
                    pass


def receive(event):
    # Use the raw descriptor so the daemon cannot hold a buffered I/O lock at
    # interpreter shutdown. The parent keeps stdin open until this process exits.
    fd = sys.stdin.fileno()
    data = bytearray()
    while b"\n" not in data:
        chunk = os.read(fd, 65536)
        if not chunk:
            raise ValueError("未收到完整请求。")
        data.extend(chunk)
    request, _, extra = data.partition(b"\n")
    if extra:
        # Both frames arrived before Python started. Do not race dispatch.
        event.request_stop()
        return json.loads(request)

    def listen():
        try:
            os.read(fd, 1)  # Either a cancellation line or EOF if the parent died.
        except OSError:
            pass
        event.request_stop()

    threading.Thread(target=listen, daemon=True).start()
    return json.loads(request)


def failure_message(exc, op):
    message = str(exc) or type(exc).__name__
    lower = message.lower()
    if (isinstance(exc, OSError) and (exc.errno == 28 or getattr(exc, "winerror", None) == 112)
            or "no space left" in lower or "not enough space on the disk" in lower
            or "max_temp_directory_size" in lower or "database or disk is full" in lower):
        return "临时空间不足。请检查拆分库和系统临时目录所在磁盘的可用空间。"
    if isinstance(exc, (MemoryError, duckdb.OutOfMemoryException)) or "out of memory" in lower:
        # Keep the allocation and used/limit figures but omit generic SQL tips.
        hint = ("旧库可先在「配置维护」另存低内存副本。重试前请核对库内行数，同一业务日的文件仍需一次选齐。"
                if op in {"import", "import_checked"} else "")
        return ("内存不足。请关闭占用内存较多的应用，并检查临时磁盘空间。"
                + hint + "\n" + message.splitlines()[0][:300])
    if isinstance(exc, duckdb.IOException) and "lock" in lower:
        return "拆分库正被占用，请先关闭原拆分工具或其他使用此库的程序再重试。"
    return message


def main():
    event = JobEvent()
    request = {}
    budget = phase = ""

    def report(text):
        nonlocal budget, phase
        # Only include these fixed-format messages in a memory report. Other
        # progress messages may contain a file path or a customer name.
        if text.startswith("逐份处理 · "):
            budget = text
        elif text.startswith(("正在读取文件 ", "正在读取旧批次文件 ", "文件 ", "旧批次文件 ")):
            phase = text
        send({"progress": text})

    try:
        request = receive(event)
        result = dispatch(request["op"], request["args"], report, event)
        send({"result": result})
    except Exception as exc:
        if event.committed:
            error = "数据已提交，刷新拆分库信息失败。请重新打开拆分库核对批次，勿重复导入。" + str(exc)
        elif event.is_set():
            error = "任务已停止。"
            if isinstance(request, dict) and request.get("op") in {"import", "import_checked", "migrate"}:
                error += "本批未提交，原数据保留。"
            if isinstance(request, dict) and request.get("op") == "export":
                if isinstance(request.get("args"), dict) and request["args"].get("separate") is True:
                    error += "本批未发布，已有交付目录保留。"
                else:
                    error += "已生成的工作簿可能仍在输出目录中。"
        else:
            error = failure_message(exc, request.get("op") if isinstance(request, dict) else None)
            if budget and error.startswith("内存不足"):
                error = "\n".join(filter(None, (error, budget, phase)))
        send({"error": error})


def self_test():
    """Exercise the frozen helper without opening user data or reading the index."""
    from openpyxl import Workbook, load_workbook

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        db = str(root / "既有拆分库.duckdb")
        rows = [["客户", "编码", "年", "月", "日"], ["甲", "001", 2026, 1, 2]]
        for name, value in (("正式批次", "001"), ("查询专用", "002")):
            wb = Workbook()
            wb.active.append(rows[0])
            wb.active.append(["甲", value, 2026, 1, 2])
            wb.save(root / f"{name}.xlsx")
            wb.close()
        dispatch("create", dict(db=db))
        inputs = dict(db=db, files=[str(root / "正式批次.xlsx")])
        check = dispatch("import_preview", inputs)
        if check["days"] != [dict(date="2026-01-02", oldRows=0, newRows=1)]:
            raise AssertionError("拆分库导入预检错误")
        dispatch("import_checked", dict(inputs, stamp=check["stamp"]))
        count = dispatch("info", dict(db=db))["rows"]
        found = dispatch("lookup", dict(db=db, q="甲", field="", offset=0, limit=10))
        if count != 1 or found["rows"] != [["甲", "001", "2026", "1", "2"]]:
            raise AssertionError("拆分库重启或只读查询结果不正确")
        copy_path = str(root / "低内存副本.duckdb")
        copied = dispatch("compact_copy", dict(db=db, path=copy_path))
        if copied["blockBytes"] != 32768 or dispatch(
            "lookup", dict(db=copy_path, q="甲", field="", offset=0, limit=10)
        ) != found:
            raise AssertionError("低内存副本或只读复核错误")
        frames = []
        streamed = dispatch("query_source", dict(db=db), emit=frames.append)
        if streamed != {"rows": 1} or list(map(json.loads, frames)) != [
            {"source": {"headers": rows[0], "total": count}}, {"chunk": found["rows"]},
        ]:
            raise AssertionError("拆分库只读数据源错误")
        args = dict(db=db, selected=rows[0], customer="客户", region="", regionConfig="",
                    start="", end="", names=[], output=str(root / "交付"))
        preview = dispatch("preview", args)
        result = dispatch("export", dict(args, stamp=preview["stamp"]))
        path = root / "交付" / "2026-01-02" / "未分区" / "甲.xlsx"
        with closing(load_workbook(path, read_only=True, data_only=True)) as book:
            content = [list(row) for row in book.active.values]
        if (content != rows or result["rows"] != 1 or preview["files"] != 1
                or not Path(result["manifest"]).is_file()):
            raise AssertionError("拆分预览、输出或清单错误")


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
    else:
        main()

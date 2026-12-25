"""One local split operation per process. The query viewer has no write path."""
from __future__ import annotations

import hashlib
import json
import os
import sqlite3
import sys
import tempfile
import threading
from contextlib import closing
from datetime import date
from pathlib import Path

import duckdb
import core
from warehouse import Warehouse, cancelled

PLAN = {"db", "selected", "customer", "region", "regionConfig", "start", "end", "names", "output"}
REQUESTS = {
    "config": {"customerConfig", "regionConfig"},
    "create": {"db"},
    "info": {"db"},
    "checkpoint": {"db"},
    "import": {"db", "files"},
    "migrate": {"db", "path"},
    "preview": PLAN,
    "export": PLAN | {"stamp"},
    "lookup": {"db", "q", "field", "offset", "limit"},
}


def validate(op, args):
    # No operation accepts row payloads, a search index or a working directory.
    if op not in REQUESTS or not isinstance(args, dict) or args.keys() != REQUESTS[op]:
        raise ValueError("拆分请求类型或参数不正确，请重试。")
    for key, value in args.items():
        if key in ("files", "names", "selected"):
            if not isinstance(value, list) or any(not isinstance(v, str) or not v.strip() for v in value):
                raise ValueError("文件、客户或列清单中有无效项目。")
        elif key in ("offset", "limit"):
            if type(value) is not int or not 0 <= value < 2**63 or key == "limit" and not 1 <= value <= 200:
                raise ValueError("查询页码不正确，每页最多 200 行。")
        elif not isinstance(value, str):
            raise ValueError("请求中有无效字段。")
    if "db" in args and not args["db"].strip():
        raise ValueError("请先选择拆分库。")


def read_rules(path):
    if not path:
        return []
    if not Path(path).is_file():
        raise ValueError("分区配置文件不存在，请重新选择。")
    rules = core.load_region_rules(path)
    if not isinstance(rules, list) or any(
        not isinstance(r, dict) or not isinstance(r.get("matchValues", []), list) for r in rules
    ):
        raise ValueError("分区规则格式有误，请检查 regions 和 matchValues。")
    return rules


def create(path):
    if path.suffix.lower() != ".duckdb":
        raise ValueError("新建拆分库请使用 .duckdb 后缀。")
    if path.exists():
        raise ValueError("文件已存在，请用「打开库」或更换文件名。")
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        source = Path(tmp) / "new.duckdb"
        with closing(Warehouse(source)):
            pass
        # Publish only a complete, closed DuckDB file. Windows rename and POSIX
        # hard link both fail if a second creator already claimed this name.
        if os.name == "nt":
            source.rename(path)
        else:
            os.link(source, path)


def info(store, message):
    rows, batches = store.db.execute("SELECT count(*), (SELECT count(*) FROM batches) FROM details").fetchone()
    return dict(fields=list(store.fields()), dates=store.dates(), rows=rows,
                bytes=store.path.stat().st_size, batches=batches, message=message)


def lookup(store, args):
    fields = store.fields()
    if not fields:
        return dict(fields=[], rows=[], total=0)
    field = args["field"]
    if field and field not in fields:
        raise ValueError("所选字段已变化，请刷新拆分库。")
    # Never splice a user-provided field name into SQL. The physical column
    # numbers come from the original splitter's columns_catalog INTEGER keys.
    ids = dict(store.db.execute("SELECT field_key,id FROM columns_catalog").fetchall())
    def display(col):
        # Render stored amounts at full precision, omitting only the fixed
        # DECIMAL scale padding. Search the same spelling that users can copy.
        return (f"CASE WHEN union_tag({col})='m' THEN "
                f"rtrim(rtrim({col}::VARCHAR,'0'),'.') ELSE {col}::VARCHAR END")

    columns = {label: display(f"f{int(ids[key])}") for label, (_, key) in fields.items()}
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
        query = f"""SELECT {cols} FROM details {conditions}
                    ORDER BY source_id,source_row LIMIT {args['limit']} OFFSET {args['offset']}"""
        records = store.db.execute(query, params).fetchall()
        rows = [["" if v is None else str(v) for v in row] for row in records]
    return dict(fields=list(fields), rows=rows, total=total)


def revision(store, args, rules, today):
    # Include both a file revision and the latest committed snapshot. The
    # original splitter may have opened the same database since preview.
    stat = store.path.stat()
    last_batch, _ = store.restore()
    data = [stat.st_ino, stat.st_size, stat.st_mtime_ns, last_batch, rules, today,
            {k: args[k] for k in PLAN}]
    return hashlib.sha256(json.dumps(data, sort_keys=True, ensure_ascii=True).encode()).hexdigest()


def plan(store, op, args, progress, event):
    selected, customer, region = args["selected"], args["customer"], args["region"]
    fields = store.fields()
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
        result = store.export(args["output"], *options, progress=progress, event=event)
        return dict(rows=result["rows"], files=result["files"], manifest=str(result["manifest"]))
    query, params, _ = store.export_query(*options, today, grouped=True)
    groups = store.db.execute(
        f"""SELECT folder,area,customer_name,n,sum(n) OVER (),
                   sum((n-1)//{core.MAX_DATA_ROWS}+1) OVER ()
            FROM ({query}) ORDER BY folder,area,customer_name LIMIT 100""", params
    ).fetchall()
    return dict(rows=groups[0][4] if groups else 0, files=groups[0][5] if groups else 0,
                groups=[dict(date=d, region=r, customer=c, rows=n) for d, r, c, n, _, _ in groups],
                stamp=stamp)


def dispatch(op, args, progress=lambda message: None, event=None):
    validate(op, args)
    cancelled(event)
    if op == "config":
        customers = args["customerConfig"]
        if customers and not Path(customers).is_file():
            raise ValueError("预设客户配置文件不存在，请重新选择。")
        rules = read_rules(args["regionConfig"])
        return dict(customers=core.load_customer_names(customers) if customers else [],
                    regions=[str(r.get("name") or r.get("code") or "未分区") for r in rules])
    db = Path(args["db"]).resolve()
    if op == "create":
        create(db)
    readonly = op not in {"import", "migrate", "checkpoint"}
    with closing(Warehouse(db, read_only=readonly, must_exist=True)) as store:
        store.db.execute("SET memory_limit='1GiB'")
        if event is not None:
            event.store = store
        try:
            cancelled(event)
            if op == "lookup":
                return lookup(store, args)
            if op in {"preview", "export"}:
                return plan(store, op, args, progress, event)
            message = ""
            if op == "import":
                files = [Path(item).resolve() for item in args["files"]]
                if not files or len(set(files)) != len(files) or any(
                    p.suffix.lower() not in {".xlsx", ".xlsm"} or not p.is_file() or p.name.startswith("~$")
                    for p in files
                ):
                    raise ValueError("请明确选取本批次 Excel 文件，不能包含重复、缺失或临时文件。")

                def report(text):
                    nonlocal message
                    message = text
                    progress(text)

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
        return info(store, message)


def send(value):
    line = json.dumps(value, ensure_ascii=False, allow_nan=False)
    sys.stdout.buffer.write(line.encode("utf-8") + b"\n")
    sys.stdout.buffer.flush()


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

    def listen():
        try:
            if not extra:
                os.read(fd, 1)  # Either a cancellation line or EOF if the parent died.
        except OSError:
            pass
        event.set()
        current = getattr(event, "store", None)
        if current is not None:
            try:
                current.interrupt()
            except duckdb.Error:
                pass

    threading.Thread(target=listen, daemon=True).start()
    return json.loads(request)


def main():
    event = threading.Event()
    try:
        request = receive(event)
        result = dispatch(request["op"], request["args"], lambda text: send({"progress": text}), event)
        send({"result": result})
    except Exception as exc:
        if event.is_set():
            error = "任务已停止。已生成的工作簿可能仍在输出目录中。"
        elif isinstance(exc, duckdb.IOException) and "lock" in str(exc).lower():
            error = "拆分库正被占用，请先关闭原拆分工具或其他使用此库的程序再重试。"
        else:
            error = str(exc) or type(exc).__name__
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
        dispatch("import", dict(db=db, files=[str(root / "正式批次.xlsx")]))
        count = dispatch("info", dict(db=db))["rows"]
        found = dispatch("lookup", dict(db=db, q="甲", field="", offset=0, limit=10))
        if count != 1 or found["rows"] != [["甲", "001", "2026", "1", "2"]]:
            raise AssertionError("拆分库重启或只读查询结果不正确")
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

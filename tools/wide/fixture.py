"""Deterministic 100-field sales history. Only constructs new disposable test libraries."""
from contextlib import closing
from pathlib import Path
import math
import shutil
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "splitter"))
from core import sheet_columns
from warehouse import CELL, Warehouse


def fields(side, rows, *, long_owner=False):
    """One logical order line per row. A and B have different orders and column names."""
    headers, expressions = [], []

    def col(header, kind, expr, skip=None):
        headers.append(header)
        value = f"union_value({kind} := ({expr}))::{CELL}"
        if skip:
            value = f"CASE WHEN NOT ({skip}) THEN {value} END"
        expressions.append(value)

    col("年", "i", "2026::BIGINT")
    col("月", "i", "4::BIGINT")
    col("日", "i", "d")
    col("客户名称", "s", "'客户' || lpad((seq%50000)::VARCHAR,5,'0')")
    col("CRM 机会点编码" if side == "A" else "机会点编码", "s",
        "'OP-' || lpad(k::VARCHAR,8,'0')", "seq%100=0")
    change = " + IF(seq%100 IN (2,4,5,6),1,0)" if side == "B" else ""
    col("金额", "m", f"(((k*17%99991-10000{change})::DECIMAL(38,12))*0.01)::DECIMAL(38,12)")
    col("分区", "s", "['北区','南区','东区','西区'][(seq//7)%4+1]")
    col("项目名称", "s", "'项目' || (seq%25001)::VARCHAR")
    col("合同号", "s", "'HT-' || lpad((seq//4)::VARCHAR,8,'0')")
    col("负责人", "s", "repeat('测',8192) || seq::VARCHAR" if long_owner else "'员工' || (seq%782)::VARCHAR")
    col("签单日期", "s", "(DATE '2025-01-01'+(seq%365)::INTEGER)::VARCHAR")
    col("备注", "s", "'账期 ' || (seq%12+1)::VARCHAR || ' 月，到期需复核 ' || (seq%17)::VARCHAR",
        "seq%4<>1")
    # Twelve independently populated periods: 84 cells, about one in six blank.
    for m in range(1, 13):
        for j, (title, kind, expr) in enumerate([
                ("产品", "s", f"'SKU' || ((seq*{2*m+1}+{m})%701)::VARCHAR"),
                ("数量", "i", f"(seq//{m}+{m})%125"),
                ("回款", "m", f"(((seq*{m+1}+{43*m})%99991)::DECIMAL(38,12)*0.01)::DECIMAL(38,12)"),
                ("折扣率", "i", f"100-(seq//{2*m}+{m})%41"),
                ("渠道", "s", f"['直销','代理','线上','经销','分销'][(seq//{m+3})%5+1]"),
                ("状态", "s", f"['待审','锁定','完成','作废'][(seq//{m+2})%4+1]"),
                ("天数", "i", f"(seq//{m+2}+{m*3})%91")]):
            col(f"{m}月{title}", kind, expr, f"(seq//{m}+{j+m})%6=0")
    col("部门", "s", "'销售部' || (seq%29)::VARCHAR")
    col("币种", "s", "IF(seq%7=0,'USD','CNY')")
    col("项目等级", "s", "['A','B','C','D','E'][(seq//3)%5+1]")
    col("明细唯一序号", "s", "'LN-' || lpad(seq::VARCHAR,8,'0')")
    assert len(headers) == 100
    return headers, ",".join(expressions)


def create(path, side, rows, reserve_mib=2048, step=print):
    if (side not in ("A", "B") or Path(path).exists() or rows % 2000
            or math.gcd(37, rows) != 1 or not 2000 <= rows <= 10_000_000):
        raise ValueError("Expected new A/B library, 2,000–10M rows divisible by 2,000 and coprime to 37")
    headers, columns = fields(side, rows)
    per = rows // 10
    clock = time.monotonic()
    with closing(Warehouse(path)) as store:
        db = store.db
        db.execute("SET threads=1")
        db.execute("SET memory_limit='1024MiB'")
        db.execute("SET write_buffer_row_group_count=1")
        for idx in range(10):
            if shutil.disk_usage(path.parent).free < reserve_mib * 2**20:
                raise RuntimeError("Wide fixture free-space guard")
            batch = f"synthetic-{side}-{idx+1}"
            physical = f"i + {idx*per}"
            seq = physical if side == "A" else f"(({physical})*37+17)%{rows}"
            key = "seq" if side == "A" else f"seq+CASE seq%100 WHEN 1 THEN {rows} WHEN 2 THEN 1 ELSE 0 END"
            with store.transaction():
                if not idx:
                    store.prepare_columns([sheet_columns(headers)], None)
                db.execute("INSERT INTO sources VALUES (?,?,?,?,?,?)",
                           [idx+1, batch, f"{batch}.xlsx", "明细", batch, per])
                db.execute(f"""
                    INSERT INTO details
                    SELECT {idx+1},i+2,DATE '2026-04-01'+(d-1)::INTEGER,{columns}
                    FROM (SELECT *, {key} AS k FROM
                        (SELECT i,{seq} AS seq,i//{per//2}+{idx*2+1} AS d FROM range({per}) r(i)))
                """)
                store.publish(batch, None)
            store.checkpoint()
            step(f"seed {side} rows={(idx+1)*per} elapsed={time.monotonic()-clock:.1f}s bytes={path.stat().st_size}")
        assert db.execute("SELECT count(*),sum(row_count) FROM calendar").fetchone() == (20, rows)
        assert len(store.fields()) == 100
        assert db.execute("SELECT count(*),count(f4),count(f99) FROM details").fetchone() == (
            rows, rows*99//100, rows)
    return path.stat().st_size


def long_text(root, result):
    """This used to exhaust a 512 MiB DuckDB budget with only 20,000 rows."""
    import hashlib
    import json
    import tempfile
    from unittest.mock import patch
    import worker
    from checks import check, verify

    n = 20_000
    result.update(rows=n, characters=8192, duckdbMiB=512)
    with tempfile.TemporaryDirectory(prefix="long-text-", dir=root) as tmp:
        lib = Path(tmp) / "long.duckdb"
        headers, columns = fields("A", n, long_owner=True)
        with closing(Warehouse(lib)) as store:
            store.db.execute("SET threads=1")
            store.db.execute("SET memory_limit='384MiB'")
            with store.transaction():
                store.prepare_columns([sheet_columns(headers)], None)
                store.db.execute("INSERT INTO sources VALUES (?,?,?,?,?,?)",
                                 [1, "test", "synthetic.xlsx", "明细", "test", n])
                store.db.execute(f"""INSERT INTO details SELECT 1,seq+2,DATE '2026-04-15',{columns}
                                    FROM (SELECT i seq,i k,15 d FROM range({n}) r(i))""")
                store.publish("test", None)
            store.checkpoint()
        result["sourceBytes"] = lib.stat().st_size
        digest = hashlib.sha256()
        body = "测" * 8192
        seen = size = 0

        def receive(data):
            nonlocal seen, size
            digest.update(data)
            message = json.loads(data)
            if not size:
                check(message["source"] == dict(headers=headers, total=n), "Wrong long text headers")
            else:
                for row in message["chunk"]:
                    verify("A", n, seen+1, row)
                    check(row[9] == body + str(seen), "Long text truncated or reordered")
                    seen += 1
            size += len(data)

        t = time.monotonic()
        with patch.object(worker, "import_budget_mib", return_value=512):
            target = worker.dispatch("query_source", dict(db=str(lib)), emit=receive)
        result["ms"]["validateStream"] = round(1000*(time.monotonic()-t), 3)
        check(seen == target["rows"] == n, "Incomplete long text stream")
        result.update(streamBytes=size, streamDigest=digest.hexdigest())


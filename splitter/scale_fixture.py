"""Synthetic formal split history for local and Windows scale checks; no customer files."""

from contextlib import closing
from pathlib import Path

from core import sheet_columns
from warehouse import CELL, Warehouse

HEADERS = ["年", "月", "日", "客户名称", "CRM 机会点编码", "金额", "分区", "项目"]
CUSTOMER = "客户00"
ROWS = 10_000_000


def create_history(path, rows=ROWS):
    """Seed ten committed sources. Each spans two days. Customer 00 owns 20% of rows."""
    if Path(path).exists() or not 2000 <= rows <= ROWS or rows % 2000:
        raise ValueError("Use a new fixture and a multiple of 2000 up to ten million.")
    per_source = rows // 10
    with closing(Warehouse(path)) as store:
        db = store.db
        db.execute("SET threads=1")
        db.execute("SET memory_limit='512MiB'")
        db.execute("SET write_buffer_row_group_count=1")
        for source in range(1, 11):
            batch = f"history-{source}"
            with store.transaction():
                if source == 1:
                    store.prepare_columns([sheet_columns(HEADERS)], None)
                db.execute("INSERT INTO sources VALUES (?,?,?,?,?,?)",
                           [source, batch, f"synthetic-{source}.xlsx", "历史", batch, per_source])
                db.execute(f"""
                    INSERT INTO details
                    SELECT {source}, i + 2, DATE '2026-04-01' + (d - 1)::INTEGER,
                           union_value(i := 2026::BIGINT)::{CELL}, union_value(i := 4::BIGINT)::{CELL},
                           union_value(i := d)::{CELL},
                           union_value(s := '客户' || lpad(client::VARCHAR,2,'0'))::{CELL},
                           union_value(s := 'OP-' || lpad(seq::VARCHAR,8,'0'))::{CELL},
                           union_value(m := ((seq % 10001 - 5000)::DECIMAL(38,12) * 0.01)::DECIMAL(38,12))::{CELL},
                           union_value(s := CASE WHEN i % 7 < 3 THEN '北区' ELSE '南区' END)::{CELL},
                           CASE WHEN i % 19 != 0 THEN union_value(s := '项目' || (i % 503)::VARCHAR)::{CELL} END
                    FROM (
                        SELECT i, i + {(source-1)*per_source} AS seq, i // {per_source//2} + {source*2-1} AS d,
                               CASE WHEN i % 5 = 0 THEN 0 ELSE i % 20 END AS client
                        FROM range({per_source}) r(i)
                    )
                """)
                store.publish(batch, None)
            store.checkpoint()
        if db.execute("SELECT count(*), sum(row_count) FROM calendar").fetchone() != (20, rows):
            raise AssertionError("Day totals differ from synthetic history")

"""Copy a formal split database without writing to it or replacing its file."""
from contextlib import contextmanager

import duckdb

from warehouse import CELL, FORMAT, cancelled

# Fixed identifiers only. Never replay a view, macro, or DDL from an input file.
TABLES = ("library_format", "columns_catalog", "batches", "sources", "calendar", "migrated_tasks", "details")


@contextmanager
def cancellable(store, event):
    if event is not None:
        event.store = store
    try:
        cancelled(event)
        yield
    finally:
        if event is not None:
            event.store = None


def layout(db, name):
    return db.execute("""
        SELECT table_name, column_name, data_type FROM duckdb_columns()
        WHERE database_name=? AND schema_name='main' AND table_name <> 'analysis_details'
        ORDER BY table_name, column_index
    """, [name]).fetchall()


def signature(db, prefix, event):
    # A streaming aggregate checks every typed value, including nulls. Physical
    # row IDs may have gaps after replacing a day. Only batch order is material.
    metrics = {}
    for table in TABLES:
        cancelled(event)
        metrics[table] = db.execute(
            f"SELECT count(*), bit_xor(hash(t)), sum(hash(t)) FROM {prefix}{table} t"
        ).fetchone()
    metrics["latest_batch"] = db.execute(
        f"SELECT id FROM {prefix}batches ORDER BY rowid DESC LIMIT 1"
    ).fetchone()
    return metrics


def copy_to_compact(source, dest, progress, event):
    db = dest.db
    with cancellable(dest, event):
        progress("正在只读核对原拆分库…")
        db.execute(f"ATTACH {duckdb.ConstantExpression(str(source))} AS original (TYPE DUCKDB, READ_ONLY)")
        db.execute("SET enable_external_access=false")
        db.execute("SET preserve_insertion_order=true")
        with dest.transaction():
            tables = db.execute("SELECT schema_name, table_name FROM duckdb_tables() "
                                "WHERE database_name='original' AND NOT internal").fetchall()
            views = db.execute("SELECT schema_name, view_name FROM duckdb_views() "
                               "WHERE database_name='original' AND NOT internal").fetchall()
            if set(tables) != {("main", t) for t in TABLES} or set(views) - {("main", "analysis_details")}:
                raise ValueError("原库缺少标准表或包含额外表或视图，请保留原库并检查版本。")
            if db.execute("SELECT * FROM original.main.library_format").fetchall() != [(FORMAT,)]:
                raise ValueError("此文件不是支持的拆分库。")
            count = db.execute("SELECT count(*) FROM original.main.columns_catalog").fetchone()[0]
            original = layout(db, "original")
            if count != sum(row[0] == "details" for row in original) - 3:
                raise ValueError("原库字段清单与明细不一致，未生成副本。")
            for i in range(count):
                cancelled(event)
                db.execute(f"ALTER TABLE details ADD COLUMN f{i} {CELL}")
            if layout(db, "eqs_split") != original:
                raise ValueError("原库字段格式不兼容，未生成副本。")
            expected = signature(db, "original.main.", event)
            progress(f"正在复制 {expected['details'][0]:,} 行拆分明细、批次和日期记录…")
            for table in TABLES[1:]:
                cancelled(event)
                db.execute(f"INSERT INTO {table} SELECT * FROM original.main.{table}")
            dest.refresh_analysis_view()
            cancelled(event)
    return expected


def verify_compact(store, expected, event):
    with cancellable(store, event):
        if signature(store.db, "", event) != expected:
            raise ValueError("副本内容与原库不一致，未生成文件。")

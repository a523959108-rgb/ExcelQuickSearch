"""Bound wide DuckDB sorts without relying on physical row or insertion order."""

from contextlib import suppress

import duckdb

MAX_ROWS = 131_072
MAX_CELLS = 1_048_576
# The cell budget bounds numeric and short-string columns. Long text can
# dominate both the JSON vectors and the sort, outside DuckDB's buffer pool.
MAX_TEXT_BYTES = 8 * 1024 * 1024


def row_budget(width):
    return max(1, min(MAX_ROWS, MAX_CELLS // max(1, width)))


def _text_slices(db, query, params, key, lo, hi, expected, stop):
    """Split one oversized source band using only row numbers and byte lengths."""
    stop()
    lengths = db.execute(f"""
        SELECT source_row,raw_bytes FROM ({query}) scoped
        WHERE source_id=? AND source_row BETWEEN ? AND ? ORDER BY source_row
    """, [*params, key, lo, hi]).fetchall()
    if len(lengths) != expected:
        raise ValueError("文本分段与明细行数不一致，请刷新拆分库后重试。")
    start = prev = None
    count = used = 0
    for row, length in lengths:
        if prev == row:
            raise ValueError("来源行号重复，无法按原表顺序读取，请先检查拆分库。")
        if count and used + length > MAX_TEXT_BYTES:
            yield (key, start), (key, prev), count
            used = count = 0
        if not count:
            start = row
        prev = row
        count += 1
        used += length
    if count:
        yield (key, start), (key, prev), count


def _bounds(db, query, params, limit, grouped, stop, *, sizes=None):
    """Sort narrow keys once. Adjacent segments fill a batch, even across sources.

    source_row is the physical row in one source, so a band contains at most
    limit rows. A deleted day may leave gaps anywhere in a band. An explicit
    ordinal, rather than the TEMP table's storage order, survives parallel scans.
    """
    groups = "folder,area,customer_name," if grouped else ""
    if sizes and grouped:
        raise ValueError("按文本大小读取仅适用于原始行序。")
    stop()
    db.execute(f"""
        CREATE OR REPLACE TEMP TABLE eqs_ordered_bands AS
        SELECT *, row_number() OVER (ORDER BY {"folder,area,customer_name NULLS LAST," if grouped else ""}source_id,lo) AS ordinal
        FROM (
            SELECT {groups}source_id,min(source_row) AS lo,max(source_row) AS hi,count(*) AS n,
                   {"sum(raw_bytes)" if sizes else "0"} AS bytes_in_band
            FROM ({sizes or query}) base
            GROUP BY {groups}source_id,source_row // {limit}
        ) bands
    """, params)
    last = size = used = 0
    first = end = None
    while True:
        stop()
        page = db.execute("""
            SELECT * FROM eqs_ordered_bands WHERE ordinal>? ORDER BY ordinal LIMIT 2048
        """, [last]).fetchall()
        if not page:
            break
        for *key, lo, hi, n, length, last in page:
            if n > limit:
                raise ValueError("来源行号重复，无法按原表顺序读取，请先检查拆分库。")
            if size and (size + n > limit or used + length > MAX_TEXT_BYTES):
                yield first, end, size
                size = used = 0
            if sizes and length > MAX_TEXT_BYTES:
                yield from _text_slices(db, sizes, params, key[0], lo, hi, n, stop)
                continue
            if not size:
                first = (*key, lo)
            end = (*key, hi)
            size += n
            used += length
        if len(page) < 2048:
            break
    if size:
        yield first, end, size


def _predicate(first, last, grouped):
    start_id, start = first[-2:]
    end_id, end = last[-2:]
    if not grouped or first[:-2] == last[:-2]:
        # Keep range predicates directly on physical columns for row group skipping.
        if start_id == end_id:
            where = "source_id=? AND source_row BETWEEN ? AND ?"
            args = [start_id, start, end]
        else:
            where = """source_id BETWEEN ? AND ? AND (source_id>? OR source_row>=?)
                     AND (source_id<? OR source_row<=?)"""
            args = [start_id, end_id, start_id, start, end_id, end]
        if grouped:
            where += " AND folder=? AND area=? AND customer_name IS NOT DISTINCT FROM ?"
            args.extend(first[:-2])
        return where, args

    def key(bound):
        day, region, customer, fid, row = bound
        return [day, region, customer is None, customer or "", fid, row]

    # DuckDB's ORDER BY uses NULLS LAST. Spell that out in the tuple comparison
    # so an empty customer neither disappears nor aliases a literal name.
    expr = "(folder,area,customer_name IS NULL,coalesce(customer_name,''),source_id,source_row)"
    # DuckDB 1.5 folds two comparisons into BETWEEN, which does not
    # accept a struct. Keep each inclusive bound in its own branch.
    return f"CASE WHEN {expr} >= (?,?,?,?,?,?) THEN {expr} <= (?,?,?,?,?,?) ELSE false END", key(first) + key(last)


def detail_page(db, projection, conditions, params, offset, limit, stop):
    """Resolve a page of physical row IDs inside this read-only connection.

    Keep all the potentially wide cell expressions out of the OFFSET sort.
    On deep pages skip complete bands by count, then sort only the relevant
    band(s). The physical row IDs live for this statement only.
    """
    db.execute("SET threads=1")
    budget = row_budget(3)
    keys = f"SELECT rowid AS rid,source_id,source_row FROM details {conditions}"
    deep = offset + limit > budget
    ranges = _bounds(db, keys, params, budget, False, stop) if deep else [(None, None, None)]
    result = []
    try:
        for first, last, size in ranges:
            if deep and offset >= size:
                offset -= size
                continue
            stop()
            where, args = _predicate(first, last, False) if deep else ("true", [])
            take = min(limit, size - offset) if deep else limit
            rows = db.execute(f"""
                SELECT {projection} FROM details
                WHERE rowid IN (
                    SELECT rid FROM ({keys}) eligible WHERE {where}
                    ORDER BY source_id,source_row LIMIT ? OFFSET ?
                ) ORDER BY source_id,source_row
            """, [*params, *args, take, offset]).fetchall()
            if deep and len(rows) != take:
                raise ValueError("明细页与分批统计不一致，请刷新拆分库后重试。")
            result.extend(rows)
            limit -= len(rows)
            if not limit:
                break
            offset = 0
    finally:
        if deep:
            _drop_ranges(db)
    return result


def _drop_ranges(db):
    # Cancellation may also interrupt DuckDB. Never replace the original
    # error, or touch a persistent table of the same name.
    with suppress(duckdb.Error):
        db.execute("DROP TABLE IF EXISTS temp.main.eqs_ordered_bands")


def ordered_rows(db, query, params, width, total, stop, *, grouped=False, sizes=None):
    """The base query includes source_id and source_row but no ORDER BY."""
    # In DuckDB 1.5 a parallel Relation.fetchone() with insertion order
    # disabled can deliver sorted chunks in task completion order, even for
    # a single 10k-row window. A group may then recur and overwrite itself.
    # This connection belongs to one worker job. Keep its consumer serial.
    db.execute("SET threads=1")
    order = ("folder,area,customer_name NULLS LAST," if grouped else "") + "source_id,source_row"
    sql = f"SELECT * EXCLUDE(source_id,source_row) FROM ({query}) base"
    budget = row_budget(width)
    batched = total > budget or sizes is not None
    if batched:
        ranges = _bounds(db, query, params, budget, grouped, stop, sizes=sizes)
    else:
        ranges = [(None, None, None)]
    try:
        for first, last, expected in ranges:
            stop()
            where, args = _predicate(first, last, grouped) if batched else ("true", [])
            records = db.sql(f"{sql} WHERE {where} ORDER BY {order}", params=[*params, *args])
            count = 0
            for row in iter(records.fetchone, None):
                count += 1
                yield row
            if expected is not None and count != expected:
                raise ValueError("分批读取的行数与计划不一致，请检查拆分库后重试。")
    finally:
        if batched:
            _drop_ranges(db)

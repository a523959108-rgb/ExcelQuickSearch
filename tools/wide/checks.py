"""End-to-end assertions on the Windows desktop engine API. No direct query shortcuts."""
from decimal import Decimal
from math import ceil
from statistics import median


def check(value, message):
    if not value:
        raise AssertionError(message)


def summary(items):
    return {"samples": len(items), "medianMs": median(items),
            "p95Ms": sorted(items)[ceil(len(items)*.95)-1], "maxMs": max(items)}


def physical(key, side, n):
    """Return the one-based source position, undoing the B permutation."""
    return 1 + (key if side == "A" else ((key-17)*pow(37, -1, n)) % n)


def keys(side, n, row):
    index = row-1
    seq = index if side == "A" else (index*37+17) % n
    key = seq
    if side == "B":
        if seq % 100 == 1:
            key += n
        elif seq % 100 == 2:
            key += 1
    return seq, "" if not key % 100 else f"OP-{key:08d}"


def verify(side, n, row, values):
    k, code = keys(side, n, row)
    check(len(values) == 100 and values[4] == code and values[99] == f"LN-{k:08d}",
          f"Bad order, key or width on {side} row {row}")


def library(call, n, pair):
    info = call("info", "get")
    catalog = call("catalog", "catalog")
    tabs = {x["file"][0]: dict(x, column=x["headers"][4]) for x in catalog}
    check(set(tabs) == set("AB" if pair else "A"), "Incorrect workspaces")
    for tab in tabs.values():
        check(tab["rows"] == n and len(tab["headers"]) == 100, "Incorrect dimensions")
    return info, tabs


def reconcile(find, size, n, spread=False, mode="exact"):
    if spread:
        indices = [((i*37)%(n//100))*100 + 10+i%80 for i in range(size-1)]
    else:
        indices = [(i//90)*100+i%90+9 for i in range(size-1)]
    inputs = [f"OP-{i:08d}" for i in indices] + ["NO-SUCH-KEY"]
    tag = f"spread_{mode}_{size}" if spread else f"batch{size}"
    batch = find(tag, "batch", entries=inputs, mode="reconcile",
                 returnColumns=["客户名称", "金额", "明细唯一序号"], matchMode=mode)
    check(batch["total"] == size-1 and batch["unmatchedKeywords"] == ["NO-SUCH-KEY"]
          and len(batch["main"]) == size, f"Incorrect batch of {size}")
    for pos, (key, row) in enumerate(zip(inputs, batch["main"], strict=True)):
        check(row["inputRow"] == pos+1 and row["raw"] == key, f"{tag} input order {pos}")
        if pos == size-1:
            check(row["status"] == "none" and row["count"] == 0
                  and not any(row["output"]), f"{tag} incorrect unmatched row")
            continue
        k = indices[pos]
        customer, amount, line = row["output"]
        check(row["status"] == "one" and row["count"] == 1 and customer == f"客户{k%50000:05d}"
              and line == f"LN-{k:08d}" and Decimal(amount) == Decimal(k*17%99991-10000)/100,
              f"{tag} incorrect returned fields at {pos}")


def region_b(n, skip, take):
    positions = []
    for turn in range(37):
        lo = max(0, (turn*n-17+36)//37)
        hi = min(n, ((turn+1)*n-17+36)//37)
        cycle = [i for i in range(28) if ((lo+i)*37+17-turn*n) % 28 < 7]
        whole, rest = divmod(hi-lo, 28)
        count = whole*len(cycle) + sum(i < rest for i in cycle)
        if skip >= count:
            skip -= count
            continue
        for i in range(skip, min(count, skip + take - len(positions))):
            positions.append(lo + i//len(cycle)*28 + cycle[i%len(cycle)])
        if len(positions) == take:
            return positions
        skip = 0
    return positions


def region_pages(find, name, n, label_prefix, **criteria):
    for quick in (True, False):
        page = find(f"{label_prefix}_{'quick' if quick else 'total'}",
                    **criteria,
                    quick=quick, limit=50)
        check(len(page["items"]) == 50 and all(hit["values"][6] == "北区" for hit in page["items"]),
              "Wrong regional filter")
        if not quick:
            check(page["total"] == n//28*7 + min(n%28, 7), "Incorrect total for 北区")
    # Jump by rank, then validate source order including the permuted B
    # sheet. The expected positions use an independent 28-row cycle.
    total = page["total"]
    for label, offset in (("middle", total//2), ("last", total-50), ("back", 0)):
        window = find(f"{label_prefix}_{label}", group=page["groups"][0]["key"],
                      **criteria,
                      quick=True, itemsOnly=True, limit=50, offset=offset)
        check(len(window["items"]) == 50 and window["hasMore"] == (offset+50 < total),
              f"Wrong regional page {label}")
        if name == "A":
            expected = [i//7*28+i%7 for i in range(offset, offset+50)]
        else:
            # B wraps every n/37 rows. Count matches over full cycles
            # per segment. Do not allocate a Python list of n positions.
            expected = region_b(n, offset, 50)
        for pos, hit in zip(expected, window["items"], strict=True):
            verify(name, n, pos+1, hit["values"])
            check(hit["values"][6] == "北区", "Non-match in regional page")


def global_pages(call, n, tabs):
    """A single result page can straddle whole snapshots in rowid order."""
    total = n//28*7 + min(n % 28, 7)
    for mode, term in [("any", "北区"), ("column", "分区:北区")]:
        for label, offset in [("first", 0), ("boundary", total-10), ("last", 2*total-20)]:
            page = call(f"global_{mode}_{label}", "search", query=term, groupBy="sheet",
                        limit=20, offset=offset)
            check(page["total"] == 2*total and len(page["groups"]) == 2 and
                  page["hasMore"] == (offset+20 < 2*total), "Incorrect combined result size")
            a = range(offset, min(offset+20, total))
            expected = [("A", i//7*28+i % 7) for i in a]
            expected += [("B", i) for i in region_b(n, max(offset-total, 0), 20-len(a))]
            check(len(expected) == 20, "Reference page incomplete")
            for (side, i), hit in zip(expected, page["items"], strict=True):
                check(hit["fileId"] == tabs[side]["fileId"] and hit["values"][6] == "北区",
                      "Cross-window row misplaced")
                verify(side, n, i+1, hit["values"])
    key = call("global_code", "search", query="OP-00000009")
    check(key["total"] == 2, "Global key search missed a table")
    for side, hit in zip("AB", key["items"], strict=True):
        verify(side, n, physical(9, side, n), hit["values"])


def query(call, n, result, pair, extended=False):
    _, tabs = library(call, n, pair)
    if pair and extended:
        global_pages(call, n, tabs)
    for name, tab in tabs.items():
        def find(tag, op="search", **args):
            if op == "batch":
                args["columnFilter"] = tab["column"]
            return call(f"{name}_{tag}", op, sheetScope=[tab], **args)

        for offset in (0, n//2, n-20):
            page = find(f"browse{offset}", offset=offset, limit=20)
            check(page["total"] == n and len(page["items"]) == 20, "Browse incomplete")
            for i, hit in enumerate(page["items"]):
                verify(name, n, offset+i+1, hit["values"])
        for col, code in [(4, f"OP-{n-1:08d}"), (99, f"LN-{n//2+8:08d}")]:
            hit = find(f"search{col+1}", query=code)
            check(hit["total"] == 1 and hit["items"][0]["values"][col] == code, "Search missed")
        count = find("customer", query="客户00007", limit=20)
        check(count["total"] == 1+(n-8)//50000, "Incorrect customer count")
        for size in (500, 2000):
            if n < size*2:
                continue
            reconcile(find, size, n)
            if pair and extended and size == 2000 and n >= 100_000:
                for mode in ("exact", "contains"):
                    reconcile(find, size, n, True, mode)
        if not pair:
            continue
        source = tabs["B" if name == "A" else "A"]
        source_name = source["file"][0]
        for method in ("exact", "contains"):
            samples = []
            for i in range(25):
                key = ((n//100-1)*i//24)*100+11+i
                tag = f"link_{method}_{i}"
                value = f"OP-{key:08d}"
                linked = find(tag, linkedCell=dict(source=source, column=source["column"],
                                                   value=value, matchMode=method))
                samples.append(result["ms"][f"{name}_{tag}"])
                check(linked["total"] == 1 and linked["items"][0]["fileId"] == tab["fileId"],
                      "Incorrect linked scope")
                verify(name, n, physical(key, name, n), linked["items"][0]["values"])
            result[f"{source_name}to{name}_{method}"] = summary(samples)
        if extended:
            link = dict(source=source, column="分区", value="北区", matchMode="exact")
            region_pages(find, name, n, "region", linkedCell=link)
            region_pages(find, name, n, "unqualified", query="北区")
            region_pages(find, name, n, "qualified", query="分区:北区")
            miss = find("switch_field", query="项目名称:北区")
            check(not miss["items"] and not miss["total"], "Stale page from previous filter")
        if name == "B":
            for key, expected in ((1, 0), (3, 2)):
                linked = find(f"duplicates{key}", linkedCell=dict(source=source, column=source["column"],
                                                                 value=f"OP-{key:08d}", matchMode="exact"))
                check(linked["total"] == expected, "Lost duplicate or false positive")
                if expected:
                    for hit, pos in zip(linked["items"], sorted(physical(i, name, n) for i in (2, 3)), strict=True):
                        verify(name, n, pos, hit["values"])


def align(call, n, result, direction, full=True, tail=False, multi=False):
    info, tabs = library(call, n, True)
    left, right = direction
    a, b = tabs[left], tabs[right]
    forward = left == "A"
    args = dict(source=a, target=b, dbId=info["dbId"], revision=info["revision"],
                limit=50, hideEmpty=True)
    if tail:
        a["column"] = b["column"] = "明细唯一序号"
        expected = dict(total=n, details=n, distinct=n, one=n, many=0, blank=0, none=0)
    else:
        fields = ["金额"] if not multi else [
            "客户名称", "金额", "项目名称", "合同号", "3月数量", "6月产品", "6月回款", "7月状态",
            "9月折扣率", "12月渠道", "币种", "明细唯一序号"]
        indices = [a["headers"].index(field) for field in fields]
        check([b["headers"][i] for i in indices] == fields, "Target field ordering")
        args["checks"] = [dict(source=field, target=field) for field in fields]
        result["compareColumns"] = [i+1 for i in indices]
        u = n//100
        expected = dict(total=n+u if forward else n, details=98*u, distinct=(98 if forward else 97)*u,
                        one=(96 if forward else 98)*u, many=u if forward else 0, blank=u,
                        none=(2 if forward else 1)*u, different=4*u, same=94*u, bothBlank=0)
    plan = call("prepare", "align_prepare", **args)
    args["planId"] = plan["planId"]
    result["plan"] = {k: plan[k] for k in ("reason", "threads", "sourceCount", "targetCount") if k in plan}

    def page(label, offset=0, status="all", unique=False):
        v = call(label, "align_page", offset=offset, status=status, uniqueTargets=unique, **args)
        check(len(v["items"]) == min(50, v["total"]-offset), f"{label} page length")
        for item in v["items"]:
            verify(left, n, item["sourceRow"], item["left"])
            if item["targetRow"] is None:
                check(item["status"] in ("blank", "none") and not item["right"], "Wrong missing match")
                continue
            verify(right, n, item["targetRow"], item["right"])
            if tail:
                check(item["left"][99] == item["right"][99], "Tail alignment")
            else:
                check(item["left"][4] and item["left"][4] == item["right"][4], "Wrong linked ID")
                changed = [i for i, j in enumerate(indices)
                           if item["left"][j].strip() != item["right"][j].strip()]
                check(item["changed"] == changed, f"{label} incorrect differing field list")
                check(item["verdict"] == ("different" if changed else "same"), "Wrong value comparison")
                if status == "different":
                    check(changed, "Difference filter")
        return v

    first = page("first")
    result["counts"] = {k: first[k] for k in expected}
    result["ms"]["firstResult"] = result["ms"]["prepare"] + result["ms"]["first"]
    check(result["counts"] == expected, f"{result['counts']} != {expected}")
    if full:
        page("middle", expected["total"]//2)
        last = page("last", expected["total"]-50)
        check(last["items"][-1]["sourceRow"] == n, "Tail row was lost")
        if not tail:
            different = page("differences", expected["different"]-20, "different")
            check(different["total"] == expected["different"], "Difference totals")
            unique = page("unique", expected["distinct"]-20, unique=True)
            check(unique["total"] == expected["distinct"], "Target de-duplication")
            check(page("return")["items"] == first["items"], "Unstable first page")
    call("drop", "align_drop", **args)



def repeated(call, n, result):
    """One live engine. High fan-out totals must never materialize the product."""
    info, tabs = library(call, n, True)
    check(n % 50_000 == 0 and n >= 100_000, "Repeated key fixture size")
    for field, direction in (("客户名称", "AB"), ("分区", "BA"), ("客户名称", "BA"), ("分区", "AB")):
        left, right = direction
        customer = field == "客户名称"
        prefix = ("customer_" if customer else "region_") + direction
        groups = [n//28*7 + min(7, max(0, n%28-i*7)) for i in range(4)]
        total = n * (n//50_000) if customer else sum(k*k for k in groups)
        args = dict(source=dict(tabs[left], column=field), target=dict(tabs[right], column=field),
                    dbId=info["dbId"], revision=info["revision"], limit=50, hideEmpty=True)
        plan = call(prefix+"_prepare", "align_prepare", **args)
        args["planId"] = plan["planId"]
        result.setdefault("fanout", {})[prefix] = dict(expected=total, reason=plan.get("reason"))
        for label, offset, unique in (("first", 0, False), ("middle", total//2, False),
                                      ("last", total-50, False), ("distinct", n-50, True)):
            v = call(prefix+"_"+label, "align_page", offset=offset, status="all", uniqueTargets=unique, **args)
            check(v["total"] == (n if unique else total) and v["distinct"] == n
                  and v["many"] == n and len(v["items"]) == 50, f"{prefix} {label} fan-out totals")
            if label == "first":
                result["fanout"][prefix].update(total=v["total"], distinct=v["distinct"])
                check(v["items"][0]["sourceRow"] == 1, "Fan-out lost first row")
            if label == "last":
                check(v["items"][-1]["sourceRow"] == n, "Fan-out lost last row")
            for item in v["items"]:
                check(item["status"] == "many", "Expected one-to-many")
                verify(left, n, item["sourceRow"], item["left"])
                verify(right, n, item["targetRow"], item["right"])
                key = 3 if customer else 6
                check(item["left"][key] == item["right"][key], "Repeated field mismatch")
        # A linked lookup in the same process must be independent of the active plan.
        link = call(prefix+"_link", "search", sheetScope=[tabs[right]], limit=1,
                    linkedCell=dict(source=tabs[left], column=tabs[left]["column"],
                                    value="OP-00000009", matchMode="exact"))
        check(link["total"] == 1, "Lost the linked query while a comparison was open")
        verify(right, n, physical(9, right, n), link["items"][0]["values"])
        call(prefix+"_drop", "align_drop", **args)


def left(call, n, result):
    """Exercise the actual source menu, paging and a filtered reconciliation."""
    info, tabs = library(call, n, True)
    north = dict(column="分区", values=["北区"])
    dollars = dict(column="币种", values=["USD"])
    region_count = n//28*7 + min(n%28, 7)
    us_count = (n+27)//28

    # The independent reference repeats every lcm(100,28)=700 rows.
    def number_of(*remainders):
        return sum((n+699-i)//700 for i in range(700) if i % 28 < 7 and i % 100 in remainders)

    for name, tab in tabs.items():
        base = {i: tab[i] for i in ("fileId", "sheet", "block")}

        def find(tag, op="search", **args):
            return call(f"{name}_{tag}", op, **base, groupBy="sheet", query="", **args)

        def counts(tag, column, rules=(), word=""):
            reply = find(tag, "lookup_values", column=column, sourceFilters=rules, searchValue=word)
            check(not reply["hasMore"], "Unexpected truncation")
            return {v["label"]: v["count"] for v in reply["items"]}

        regions = counts("regions", "分区")
        check(regions["北区"] == region_count and len(regions) == 4 and sum(regions.values()) == n,
              "Incorrect filtered region counts")
        check(counts("currencies", "币种", [north, dollars]) ==
              {"USD": us_count, "CNY": region_count-us_count}, "Current column was not excluded")
        check(counts("customer", "客户名称", word="客户00007") == {"客户00007": n//50_000},
              "Incorrect customer menu search")
        region_pages(find, name, n, "master", sourceFilters=[north])
        both = find("combined", sourceFilters=[north, dollars], limit=50, offset=us_count-50)
        check(both["total"] == us_count and len(both["items"]) == 50, "Incorrect filter intersection")
        check(both["groups"][0]["empty"] == ["备注"], "Incorrect empty-column detection after filtering")
        for item in both["items"]:
            check(item["values"][6] == "北区" and item["values"][97] == "USD", "Filter cross-over")
        exact = find("identifier", sourceFilters=[dict(column="客户名称", values=["客户00007"])], limit=50)
        check(exact["total"] == n//50_000 and all(h["values"][3] == "客户00007" for h in exact["items"]),
              "Wrong projected filter")

        # Standard search has a separate menu contract and grouping, but
        # must count the same rows, including blanks, behind the first page.
        group = both["groups"][0]["key"]
        scope = dict(group=group)
        stats = find("profile_region", "profile_values", column="分区", filters=[dict(north, group=group)], **scope)
        check(stats["total"] == n and stats["distinct"] == 4 and stats["blank"] == 0 and
              {r["label"]: r["count"] for r in stats["items"]} == regions, "Bad standard menu")
        by_name = find("profile_customer", "profile_values", column="客户名称",
                       searchValue="客户00007", **scope)
        check(by_name["total"] == n and by_name["matched"] == n//50_000 and
              by_name["items"][0]["label"] == "客户00007", "Bad customer profile")
        last = find("profile_tail", "profile_values", column="明细唯一序号",
                    searchValue=f"LN-{n-1:08d}", **scope)
        check(last["total"] == n and last["matched"] == 1 and last["blank"] == 0,
              "Missing last key in column 100")
        stats = find("profile_blank", "profile_values", column=tab["column"],
                     searchValue="OP-00000003", filters=[north], **scope)
        check(stats["total"] == region_count and stats["blank"] == number_of(0)
              and stats["matched"] == (1 if name == "A" else 2), "Bad blank count or duplicate key")
        region_pages(find, name, n, "standard", filters=[dict(north, group=group)])

    blank, none, many = number_of(0), number_of(1, 2), number_of(3)
    different = number_of(3, 4, 5, 6)
    details = region_count - blank - none + many
    expected = dict(total=region_count+many, details=details, distinct=details,
                    one=details-2*many, many=many, blank=blank, none=none,
                    different=different, same=details-different, bothBlank=0)
    args = dict(source=tabs["A"], target=tabs["B"], dbId=info["dbId"], revision=info["revision"],
                limit=50, hideEmpty=True, sourceFilters=[north], checks=[dict(source="金额", target="金额")])
    plan = call("filteredPrepare", "align_prepare", **args)
    args["planId"] = plan["planId"]
    for label, offset in (("first", 0), ("middle", expected["total"]//2), ("last", expected["total"]-50)):
        page = call("filtered_"+label, "align_page", offset=offset, **args)
        result["counts"] = {k: page[k] for k in expected}
        check(result["counts"] == expected, f"Filter lost during alignment {result['counts']} != {expected}")
        check(len(page["items"]) == 50, "Short filtered page")
        for row in page["items"]:
            verify("A", n, row["sourceRow"], row["left"])
            check(row["left"][6] == "北区", "Wrong source region")
            if row["targetRow"] is not None:
                verify("B", n, row["targetRow"], row["right"])
                check(row["right"][4] == row["left"][4] != "", "Incorrect regional key")
                check((row["left"][5] != row["right"][5]) == (row["verdict"] == "different"),
                      "Incorrect regional amount")
    call("drop", "align_drop", **args)


def order(call, n, result):
    """Wide sheets must not buffer complete rows or re-sort every page."""
    _, tabs = library(call, n, True)
    regions = {v: n//28*7 + min(max(n%28-7*i, 0), 7)
               for i, v in enumerate(("北区", "南区", "东区", "西区"))}
    north = dict(column="分区", values=["北区"])
    us = (n+27)//28
    for name, tab in tabs.items():
        base = {i: tab[i] for i in ("fileId", "sheet", "block")}

        def find(tag, **args):
            return call(f"{name}_{tag}", "search", **base, groupBy="sheet", limit=50, **args)

        for offset, tag in [(0, "first"), (us-50, "last")]:
            page = find(f"mixed_{tag}", query="币种:USD", sourceFilters=[north], offset=offset)
            check(page["total"] == us and len(page["items"]) == 50, "Filter plus search lost rows")
            check(all(i["values"][6] == "北区" and i["values"][97] == "USD" for i in page["items"]),
                  "Filter plus search false match")
        for desc in (False, True):
            prior = sum(total for district, total in regions.items()
                        if (district > "北区" if desc else district < "北区"))
            for skip, tag in [(0, "first"), (regions["北区"]-50, "last")]:
                page = find(f"district_{'desc' if desc else 'asc'}_{tag}", query="",
                            sort=dict(column="分区", desc=desc), offset=prior+skip)
                check(page["total"] == n and len(page["items"]) == 50, "Incomplete sorted region page")
                expected = ([i//7*28+i%7 for i in range(skip, skip+50)] if name == "A"
                            else region_b(n, skip, 50))
                for item, pos in zip(page["items"], expected, strict=True):
                    check(item["values"][6] == "北区", "Wrong district sort direction")
                    verify(name, n, pos+1, item["values"])

        desc = name == "B"
        for tag, offset in (("first", 0), ("middle", n//2), ("last", n-50), ("back", 0)):
            page = find(f"line_{tag}", query="", sort=dict(column="明细唯一序号", desc=desc),
                        offset=offset)
            check(page["total"] == n and len(page["items"]) == 50 and page["hasMore"] == (offset+50 < n),
                  "Wrong page for unique key in column 100")
            for i, item in enumerate(page["items"], start=offset):
                key = n-1-i if desc else i
                verify(name, n, physical(key, name, n), item["values"])
        # Export the last 50 ranks. Only the middle ten may include
        # the customer field. A withheld cell must stay blank after the union.
        group = page["groups"][0]["key"]
        fields = ["明细唯一序号", "客户名称"]
        ranges = [dict(group=group, first=n-50, last=n-1, columns=fields[:1]),
                  dict(group=group, first=n-30, last=n-21, columns=fields[1:])]
        selection = dict(ids=[], ranges=ranges, columns={group: fields})
        rows = call(f"{name}_selection", "visit_sorted", **base, query="", groupBy="sheet",
                    sort=dict(column="明细唯一序号", desc=desc), selection=selection)
        check(len(rows) == 50, "Missing deep rows in sorted export")
        for i, (titles, v) in enumerate(rows):
            k = 49-i if desc else n-50+i
            client = f"客户{k%50000:05d}" if 20 <= i < 30 else ""
            check(titles == fields and v == [f"LN-{k:08d}", client], "Selection scope/order changed")
    result["counts"] = dict(sorted=n*2, mixed=us, districts=regions)

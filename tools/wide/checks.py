"""End-to-end assertions on the Windows desktop engine API. No direct query shortcuts."""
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


def query(call, n, result, pair):
    _, tabs = library(call, n, pair)
    for name, tab in tabs.items():
        def find(tag, op="search", **args):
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
            inputs = [f"OP-{(i//90)*100+i%90+9:08d}" for i in range(size-1)] + ["NO-SUCH-KEY"]
            batch = find(f"batch{size}", "batch", entries=inputs, mode="reconcile",
                         columnFilter=tab["column"], returnColumns=["客户名称", "金额", "明细唯一序号"],
                         matchMode="exact")
            check(batch["total"] == size-1 and batch["unmatchedKeywords"] == ["NO-SUCH-KEY"],
                  f"Incorrect batch of {size}")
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
        if name == "B":
            for key, expected in ((1, 0), (3, 2)):
                linked = find(f"duplicates{key}", linkedCell=dict(source=source, column=source["column"],
                                                                 value=f"OP-{key:08d}", matchMode="exact"))
                check(linked["total"] == expected, "Lost duplicate or false positive")
                if expected:
                    for hit, pos in zip(linked["items"], sorted(physical(i, name, n) for i in (2, 3)), strict=True):
                        verify(name, n, pos, hit["values"])


def align(call, n, result, direction, full=True, tail=False):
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
        args["checks"] = [dict(source="金额", target="金额")]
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
                changed = item["left"][5] != item["right"][5]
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


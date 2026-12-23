"""只读复核随附样表。仅需 Python 3.9 及以上的标准库。"""
from datetime import date, timedelta
from pathlib import Path
from xml.etree.ElementTree import fromstring
from zipfile import ZipFile


def check(value, message):
    if not value:
        raise ValueError(message)


def excel_date(number):
    return (date(1899, 12, 30) + timedelta(days=number)).isoformat()


def verify():
    path = Path(__file__).with_name("同页双表.xlsx")
    with ZipFile(path) as package:
        check(package.testzip() is None, "工作簿损坏")
        book = fromstring(package.read("xl/workbook.xml"))
        check([s.get("name") for s in book.find("{*}sheets")] == ["业务总览"], "工作表名称或数量改变")
        sheet = fromstring(package.read("xl/worksheets/sheet1.xml"))
        styles = fromstring(package.read("xl/styles.xml"))
        strings = ["".join(x.itertext()) for x in fromstring(package.read("xl/sharedStrings.xml"))]
    formats = {f.get("numFmtId"): f.get("formatCode") for f in styles.find("{*}numFmts")}
    xfs = styles.find("{*}cellXfs")
    values, formulas, display = {}, {}, {}
    for cell in sheet.findall(".//{*}c"):
        pos, kind = cell.get("r"), cell.get("t", "n")
        value, formula = cell.findtext("{*}v"), cell.findtext("{*}f")
        if formula:
            formulas[pos] = formula
            check(value not in (None, ""), f"{pos} 无缓存")
        if value in (None, ""):
            continue
        check(kind in ("n", "s", "str"), f"{pos} 数据类型异常")
        if kind == "n":
            values[pos] = float(value)
        elif kind == "s":
            values[pos] = strings[int(value)]
        else:
            values[pos] = value
        display[pos] = formats.get(xfs[int(cell.get("s", 0))].get("numFmtId"))
    expected = {"A1:H1", "J1:P1", "A2:B2", "C2:D2", "E2:G2", "H2:H3",
                "J2:K2", "L2:M2", "N2:P2", "C4:C5"}
    actual = {c.get("ref") for c in sheet.findall(".//{*}mergeCell")}
    check(actual == expected, "合并区域与样本不符")
    check(not any(pos.startswith("I") for pos in values), "I 列应为空白")
    check(values["A1"] == "订单明细" and values["J1"] == "项目计划", "表块标题异常")
    check([values[c+"3"] for c in "ABCDEFG"] == ["订单号","行号","客户","负责人","数量","单价（元）","金额（元）"]
          and values["H2"] == "交付日期", "订单列名异常")
    check([values[c+"3"] for c in "JKLMNOP"] == ["项目编码","项目名称","客户","负责人","开始日期","工期（天）","计划完成日"], "项目列名异常")
    check(len(formulas) == 7, "公式数量异常")
    check("C5" not in values, "订单第二行应继承合并的客户名称")
    values["C5"] = values["C4"]
    orders, projects = [], []
    for row in range(4, 8):
        a,b,c,d,e,f,g,h = [values[col+str(row)] for col in "ABCDEFGH"]
        check(f"E{row}*F{row}" in formulas[f"G{row}"] and g == e*f, f"G{row} 公式或缓存有误")
        check(display[f"H{row}"] == "yyyy-mm-dd", "交付日期格式异常")
        orders.append([a,int(b),c,d,e,f,g,excel_date(h)])
    for row in range(4, 7):
        j,k,l,m,n,o,p = [values[col+str(row)] for col in "JKLMNOP"]
        check(display[f"J{row}"] == "000000" and j.is_integer(), f"J{row} 应为六位补零的数值")
        check(f"N{row}+O{row}" in formulas[f"P{row}"] and p == n+o, f"P{row} 公式或缓存有误")
        check(display[f"N{row}"] == display[f"P{row}"] == "yyyy-mm-dd", "项目日期格式异常")
        projects.append([f"{int(j):06d}",k,l,m,excel_date(n),int(o),excel_date(p)])
    check(not any(col+"7" in values for col in "JKLMNOP"), "右表底部多出项目记录")
    check([r[:2] for r in orders] == [["DD-301",1],["DD-301",2],["DD-302",1],["DD-303",1]], "订单复合键错误")
    check([r[6] for r in orders] == [5400,2500,761,240] and orders[0][-1]=="2026-06-12", "金额或交付日错误")
    check([r[0] for r in projects] == ["000042","000007","000301"], "显示编号异常")
    check(projects[0] == ["000042","北辰改造","松潮数码有限公司","唐棠","2026-06-01",10,"2026-06-11"], "右侧首条记录与预期不符")
    for search, count in [("DD-301",2),("云岚 林舟",2),("000042",1),("DD-301 唐棠",0),
                          ("云岚 北辰改造",0),("星禾纺织",2)]:
        matched = sum(all(any(token in str(v) for v in r) for token in search.split()) for r in orders+projects)
        check(matched == count, f"样表逐条比对未符合预期，查询词为 {search}")
    print("样本复核通过。4 条订单，3 条项目，7 个公式缓存，6 组逐条内容比对。")
    print("该脚本仅核对样本数据，不调用检索软件、Excel 或 WPS。")


if __name__ == "__main__":
    verify()

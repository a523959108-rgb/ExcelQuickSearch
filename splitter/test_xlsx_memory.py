import threading
import unittest
from datetime import datetime
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile

from openpyxl import Workbook
from openpyxl.xml.constants import SHEET_MAIN_NS

from core import ExportCancelled
from warehouse import Warehouse
from xlsx_input import MEMORY_STRINGS_LIMIT, open_input, worksheet_rows


def write_source(path, large=False, extra=""):
    """Controlled physical rows and shared strings, including a stale dimension."""
    template = BytesIO()
    wb = Workbook()
    wb.active.title = "明细"
    wb.active["A1"] = datetime(2026, 1, 1)
    wb.save(template)
    wb.close()
    sheet = f"""<worksheet xmlns="{SHEET_MAIN_NS}">
        <dimension ref="A1:B2"/>
        <sheetData>
          <row r="1"><c r="A1" t="s"><v>0</v></c></row>
          <row r="4" customHeight="1" ht="42">
            <c r="A4" t="s"><v>1</v></c><c r="B4" t="s"><v>2</v></c>
            <c r="XFD4" s="1"/>
          </row>
          <row r="80" customHeight="1" ht="24">
            <c r="A80" t="s"><v>3</v></c><c r="B80" t="s"><v>4</v></c>
            <c r="D80" s="1"><v>46023</v></c><c r="E80"><f>1+2</f><v>3</v></c>
            <c r="F80" t="str"><f>""</f><v/></c><c r="XFD80" s="1"/>
          </row>
          <row r="82">
            <c r="A82" t="s"><v>3</v></c><c r="B82" t="s"><v>5</v></c>
          </row>
          {extra}
        </sheetData>
        <mergeCells count="1"><mergeCell ref="A1:F1"/></mergeCells>
    </worksheet>"""
    override = (b'<Override PartName="/xl/sharedStrings.xml" ContentType="application/'
                b'vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>')
    with ZipFile(template) as source, ZipFile(path, "w", ZIP_DEFLATED) as output:
        for name in source.namelist():
            data = source.read(name)
            if name == "[Content_Types].xml":
                data = data.replace(b"</Types>", override + b"</Types>")
            elif name == "xl/worksheets/sheet1.xml":
                data = sheet.encode()
            output.writestr(name, data)
        with output.open("xl/sharedStrings.xml", "w") as strings:
            strings.write(f'<sst xmlns="{SHEET_MAIN_NS}">'.encode())
            strings.write(("""
                <si><t>明细表</t></si><si><t>客户</t></si><si><t>编码</t></si>
                <si><r><t>上海</t></r><r><t>科技</t></r></si>
                <si><t>001</t></si><si><t>_x005F_ID</t></si>
            """).encode())
            if large:
                for index in range(MEMORY_STRINGS_LIMIT // 1024 + 1):
                    strings.write(b"<si><t>" + str(index).encode() + b"x" * 1024 + b"</t></si>")
            strings.write(b"</sst>")


class XlsxInputTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.source = self.root / "明细.xlsx"
        self.spill = self.root / "scratch"
        self.spill.mkdir()

    def test_spilled_shared_strings_match_small_workbook(self):
        for large in (False, True):
            with self.subTest(large=large):
                write_source(self.source, large)
                with self.source.open("rb") as handle, open_input(handle, self.spill, None) as book:
                    ws = book.worksheets[0]
                    self.assertEqual(isinstance(ws._shared_strings, list), not large)
                    if large:
                        self.assertEqual(ws._shared_strings[6 + MEMORY_STRINGS_LIMIT // 1024],
                                         str(MEMORY_STRINGS_LIMIT // 1024) + "x" * 1024)
                    with ws._get_source() as xml:
                        self.assertEqual(list(worksheet_rows(ws, xml)), [
                            (1, ["明细表"]),
                            (4, ["客户", "编码"]),
                            (80, ["上海科技", "001", None, datetime(2026, 1, 1), 3, ""]),
                            (82, ["上海科技", "_ID"]),
                        ])
                self.assertEqual(list(self.spill.iterdir()), [])

    def test_styled_tail_does_not_inflate_database_schema(self):
        write_source(self.source, large=True)
        store = Warehouse(self.root / "test.duckdb")
        self.addCleanup(store.close)
        _, names = store.import_files([self.source])
        self.assertEqual(names, ["客户", "编码", "未命名列3", "未命名列4", "未命名列5", "未命名列6"])
        self.assertEqual(store.db.execute("SELECT source_row FROM details ORDER BY source_row").fetchall(),
                         [(80,), (82,)])

    def test_real_value_at_last_column_survives(self):
        write_source(self.source, extra='<row r="84"><c r="XFD84" t="b"><v>0</v></c></row>')
        with self.source.open("rb") as handle, open_input(handle, self.spill, None) as book:
            ws = book.worksheets[0]
            with ws._get_source() as xml:
                number, row = list(worksheet_rows(ws, xml))[-1]
                self.assertEqual((number, len(row)), (84, 16384))
                self.assertIs(row[-1], False)

    def test_plain_inline_text_matches_openpyxl_and_preserves_implicit_coordinates(self):
        write_source(self.source, extra="""
            <row r="84">
              <c r="B84" t="inlineStr" s="1"><is><t xml:space="preserve"> 空 格 &amp; _x005F_X </t></is></c>
              <c t="inlineStr"><is><t/></is></c>
              <c t="inlineStr"><is><r><t>富</t></r><r><t>文本</t></r></is></c>
              <c t="inlineStr"><is><t>尾列</t></is></c>
              <c><v>12</v></c>
            </row>
        """)
        with self.source.open("rb") as handle, open_input(handle, self.spill, None) as book:
            ws = book.worksheets[0]
            ws.reset_dimensions()
            expected = list(ws.iter_rows(min_row=84, values_only=True))[0]
            with ws._get_source() as xml:
                number, row = list(worksheet_rows(ws, xml))[-1]
            self.assertEqual(number, 84)
            self.assertEqual(tuple(row), expected)
            self.assertEqual(row, [None, " 空 格 & _x005F_X ", "", "富文本", "尾列", 12])

    def test_cancel_and_bad_string_id_release_temp_files(self):
        write_source(self.source, large=True, extra='<row r="99"><c r="A99" t="s"><v>999999</v></c></row>')
        event = threading.Event()
        event.set()
        with self.assertRaises(ExportCancelled), self.source.open("rb") as handle:
            with open_input(handle, self.spill, event):
                self.fail("cancelled reader must not yield a workbook")
        self.assertEqual(list(self.spill.iterdir()), [])
        with self.assertRaisesRegex(ValueError, "共享字符串编号无效"), self.source.open("rb") as handle:
            with open_input(handle, self.spill, None) as book:
                ws = book.worksheets[0]
                with ws._get_source() as xml:
                    list(worksheet_rows(ws, xml))
        self.assertEqual(list(self.spill.iterdir()), [])

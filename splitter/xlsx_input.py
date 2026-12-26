"""Memory-bounded read-only Excel input for the splitter's snapshot importer."""

from contextlib import ExitStack, contextmanager
from struct import Struct
from tempfile import TemporaryFile

from openpyxl.cell.text import Text
from openpyxl.reader.excel import ExcelReader, SHARED_STRINGS
from openpyxl.utils.cell import coordinate_to_tuple
from openpyxl.worksheet._reader import FORMULA_TAG, INLINE_STRING, ROW_TAG, WorkSheetParser
from openpyxl.xml.constants import SHEET_MAIN_NS
from openpyxl.xml.functions import iterparse

from core import ExportCancelled

# Use the uncompressed size, not the often tiny ZIP member size.
MEMORY_STRINGS_LIMIT = 4 * 1024 * 1024
STRING_TAG = f"{{{SHEET_MAIN_NS}}}si"
TEXT_TAG = f"{{{SHEET_MAIN_NS}}}t"
OFFSET = Struct("<Q")
BOUNDS = Struct("<QQ")


def _records(source, tag, event):
    """Yield complete records, unlinking them and unrelated XML as we go.

    Clearing a row alone still leaves one empty element attached to its
    parent for every row. Keep only the ancestors and the current record.
    """
    parents = []
    record = None
    for phase, node in iterparse(source, events=("start", "end")):
        if phase == "start":
            parents.append(node)
            if node.tag == tag:
                record = node
            continue
        parents.pop()
        if node is record:
            if event is not None and event.is_set():
                raise ExportCancelled("任务已停止")
            yield node
            record = None
        if record is None:
            node.clear()
            if parents:
                parents[-1].remove(node)


class _DiskStrings:
    """Random access by shared string ID without a Python object per ID."""

    def __init__(self, source, workdir, stack, event):
        self.offsets = stack.enter_context(TemporaryFile(dir=workdir))
        self.data = stack.enter_context(TemporaryFile(dir=workdir))
        self.count = 0
        self.hot = [None] * 1024
        self.offsets.write(OFFSET.pack(0))
        for node in _records(source, STRING_TAG, event):
            # Match openpyxl.reader.strings.read_string_table, including
            # rich text runs and Excel's escape for a literal underscore.
            text = ((node[0].text or "") if len(node) == 1 and node[0].tag == TEXT_TAG
                    else Text.from_tree(node).content).replace("x005F_", "")
            self.data.write(text.encode("utf-8"))
            self.offsets.write(OFFSET.pack(self.data.tell()))
            self.count += 1
        self.offsets.flush()
        self.data.flush()

    def __getitem__(self, index):
        if not 0 <= index < self.count:
            raise ValueError(f"Excel 共享字符串编号无效：{index}")
        slot = index % len(self.hot)
        hit = self.hot[slot]
        if hit is not None and hit[0] == index:
            return hit[1]
        self.offsets.seek(index * OFFSET.size)
        start, stop = BOUNDS.unpack(self.offsets.read(BOUNDS.size))
        self.data.seek(start)
        raw = self.data.read(stop - start)
        if len(raw) != stop - start:
            raise OSError("Excel 临时字符串文件读取不完整，请检查磁盘空间。")
        text = raw.decode("utf-8")
        # Cache common names and codes, never a large block of long notes.
        if len(text) <= 512:
            self.hot[slot] = (index, text)
        return text


class _InputReader(ExcelReader):
    def read_strings(self):
        part = self.package.find(SHARED_STRINGS)
        if part is None:
            return
        member = self.archive.getinfo(part.PartName[1:])
        if member.file_size <= MEMORY_STRINGS_LIMIT:
            return super().read_strings()
        with self.archive.open(member) as source:
            self.shared_strings = _DiskStrings(source, self.workdir, self.stack, self.event)


@contextmanager
def open_input(handle, workdir, event):
    """Close both the archive and spill files even on cancellation or invalid input."""
    with ExitStack() as stack:
        reader = _InputReader(handle, read_only=True, data_only=True, keep_links=False)
        stack.callback(reader.archive.close)
        reader.stack, reader.workdir, reader.event = stack, workdir, event
        reader.read()
        yield reader.wb


class CachedValueParser(WorkSheetParser):
    """Read a cached result and its formula marker in the same XML pass."""

    def parse_cell(self, element):
        # Plain <is><t>…</t></is> is by far the commonest cell in wide
        # workbooks. Read its text directly in both passes. Leave rich text,
        # formulas (including missing caches) and typed cells to openpyxl.
        if (element.get("t") == "inlineStr" and len(element) == 1 and element[0].tag == INLINE_STRING
                and len(element[0]) == 1 and element[0][0].tag == TEXT_TAG):
            coordinate = element.get("r")
            if coordinate:
                row, self.col_counter = coordinate_to_tuple(coordinate)
            else:
                row = self.row_counter
                self.col_counter += 1
            return dict(row=row, column=self.col_counter, value=element[0][0].text or "",
                        data_type="s", style_id=int(element.get("s", 0)))
        cell = super().parse_cell(element)
        if cell["value"] is None and element.find(FORMULA_TAG) is not None:
            if element.get("t") == "str":
                cell["value"] = ""
            else:
                raise ValueError(
                    f"第 {cell['row']} 行第 {cell['column']} 列的公式缺少缓存结果，请用 Excel 重算并保存。"
                )
        return cell


def worksheet_rows(ws, xml, event=None):
    wb = ws.parent
    parser = CachedValueParser(
        xml,
        ws._shared_strings,
        data_only=True,
        epoch=wb.epoch,
        date_formats=wb._date_formats,
        timedelta_formats=wb._timedelta_formats,
    )
    for row in _records(xml, ROW_TAG, event):
        pos, cells = parser.parse_row(row)
        # Custom row heights and styles must not accumulate in the parser.
        parser.row_dimensions.clear()
        # Ignore trailing style-only cells (often XFD) without shifting gaps
        # or losing real values beyond the declared dimension or header.
        values = [None] * max((c["column"] for c in cells if c["value"] is not None), default=0)
        for cell in cells:
            if cell["column"] <= len(values):
                values[cell["column"] - 1] = cell["value"]
        yield pos, values

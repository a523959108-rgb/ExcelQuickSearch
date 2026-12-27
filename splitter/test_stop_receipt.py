"""S08 / S09 — check the actual transaction, independent of worker timing."""

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from core import ExportCancelled
from test_integrity import write_excel
from warehouse import Warehouse
from worker import JobEvent, dispatch


class ImportStopReceiptTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.db = dict(db=str(root / "正式.duckdb"))
        dispatch("create", self.db)
        head = ["年", "月", "日", "客户名称", "编号"]
        for n in (1, 5):
            source = write_excel(root / f"批次{n}.xlsx", [head] + [
                [2026, 1, 2, "甲", f"ID-{i}"] for i in range(n)
            ])
            self.args = dict(self.db, files=[str(source)])
            self.args["stamp"] = dispatch("import_preview", self.args)["stamp"]
            if n == 1:
                dispatch("import_checked", self.args)

    def test_s08_stop_between_last_write_and_commit_rolls_back(self):
        event = JobEvent()
        publish = Warehouse.publish

        def after_last_check(store, batch, signal):
            message = publish(store, batch, signal)
            signal.request_stop()
            return message

        with patch.object(Warehouse, "publish", after_last_check), self.assertRaises(ExportCancelled):
            dispatch("import_checked", self.args, event=event)
        self.assertFalse(event.committed)
        info = dispatch("info", self.db)
        self.assertEqual((info["rows"], info["batches"]), (1, 1))

    def test_s09_stop_at_commit_receipt_cannot_interrupt_metadata(self):
        event = JobEvent()
        def after_commit(message):
            if "本批无有效日期" in message:
                self.assertTrue(event.committed)
                event.request_stop()
        with patch.object(Warehouse, "interrupt") as interrupt:
            result = dispatch("import_checked", self.args, after_commit, event)
            interrupt.assert_not_called()
        self.assertTrue(result["lateCancel"])
        self.assertEqual(result["rows"], 5)
        reopened = dispatch("info", self.db)
        self.assertEqual((reopened["rows"], reopened["batches"]), (5, 2))
        self.assertEqual(result["fields"], reopened["fields"])

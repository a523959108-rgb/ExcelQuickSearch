"""Validate the adjacent schema in disposable databases. Does not scan user data."""
import json
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path


SCHEMA = Path(__file__).with_name("schema.sql").read_text(encoding="utf-8")


class ContractTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.db = Path(tmp.name) / "eqs.db"
        self.c = sqlite3.connect(self.db)
        self.addCleanup(self.c.close)
        self.c.executescript(SCHEMA)
        self.assertEqual(self.one("PRAGMA foreign_keys"), 1)
        self.assertEqual(self.one("PRAGMA journal_mode"), "wal")
        self.assertEqual(self.one("PRAGMA user_version"), 4)
        self.assertEqual(self.one("SELECT schema_version FROM app_meta"), 4)
        self.sql("INSERT INTO workspaces(root_path,path_key) VALUES ('D:/测试','d:/测试')")
        for filename in ("a", "b"):
            self.sql("INSERT INTO files(workspace_id,file_path,path_key,file_name) VALUES(1,?,?,?)",
                     filename, filename, filename)
        self.c.commit()

    def sql(self, query, *args):
        return self.c.execute(query, args)

    def one(self, query, *args):
        return self.sql(query, *args).fetchone()[0]

    def reject(self, query, *args):
        self.c.commit()
        with self.assertRaises(sqlite3.IntegrityError):
            with self.c:
                self.sql(query, *args)

    def check_integrity(self):
        self.assertFalse(self.sql("PRAGMA foreign_key_check").fetchall())
        self.assertEqual(self.one("PRAGMA integrity_check"), "ok")
        self.sql("INSERT INTO rows_fts(rows_fts,rank) VALUES('integrity-check',1)")
        self.assertEqual(self.one("SELECT count(*) FROM rows"), self.one("SELECT count(*) FROM rows_fts"))
        self.c.commit()

    def stage(self, token):
        with self.c:
            version = self.sql("""INSERT INTO file_versions(file_id,mtime_ns,size_bytes,built_ms)
                                VALUES(1,1,1,1)""").lastrowid
            left = self.sql("""INSERT INTO sheets(version_id,sheet_name,block_key,first_column_num,
                            last_column_num,header_row_num,header_depth,last_row_num,key_columns_json,
                            headers_json,schema_hash)
                            VALUES (?,'合同','left',1,2,3,2,6,'["contract"]','["合同号","客户"]','A')""",
                            version).lastrowid
            self.sql("""INSERT INTO rows(sheet_id,excel_row_num,values_json,business_key,row_digest,tokens)
                        VALUES(?,5,?,'["001"]','digest',?)""", left, json.dumps(["001", token]), "001 " + token)
        return version

    def publish(self, new, old=None):
        with self.c:
            self.sql("BEGIN IMMEDIATE")
            self.sql("UPDATE file_versions SET state='ready' WHERE id=? AND state='staging'", new)
            count = self.sql("""UPDATE files SET active_version_id=?,state='ok'
                                WHERE id=1 AND active_version_id IS ?""", new, old).rowcount
            self.assertEqual(count, 1)
            if old:
                self.sql("UPDATE file_versions SET state='retired' WHERE id=?", old)
            self.sql("UPDATE app_meta SET revision=revision+1")

    def search(self, token):
        return self.one("""SELECT count(*) FROM active_rows a JOIN rows_fts ON rows_fts.rowid=a.row_id
                           WHERE rows_fts MATCH ?""", token)

    def capture(self, kind):
        # Deliberately use the same local key in all blocks, even on the same physical row.
        with self.c:
            self.sql("""INSERT INTO snapshots(kind,group_name,dedup_key,path_key,file_path,sheet_name,
                        block_key,excel_row_num,first_column_num,key_columns_json,business_key,row_digest,
                        schema_hash,headers_json,values_json,matched_keywords_json,captured_ms,updated_ms)
                        SELECT ?,'分组','k',path_key,file_path,sheet_name,block_key,excel_row_num,
                        first_column_num,key_columns_json,business_key,row_digest,schema_hash,headers_json,
                        values_json,'["云","云岚"]',1,1 FROM active_rows""", kind)

    def test_compact_index_does_not_store_token_text(self):
        version = self.stage("旧写入方")
        with self.c:
            row = self.sql("""INSERT INTO rows(sheet_id,excel_row_num,values_json,row_digest,tokens)
                              VALUES(1,6,'["002","江河"]','second','')""").lastrowid
            self.sql("INSERT INTO rows_fts(rowid,tokens) VALUES(?,?)", row, "002 江河 江 河")
        self.publish(version)
        self.assertEqual(self.search("旧写入方"), 1)
        self.assertEqual(self.search("002 AND 江河"), 1)
        self.assertEqual(self.one("SELECT tokens FROM rows WHERE id=?", row), "")
        self.assertIsNone(self.one("SELECT tokens FROM rows_fts WHERE rowid=?", row))
        self.assertEqual(self.one("SELECT count(*) FROM sqlite_schema WHERE name='rows_fts_content'"), 0)
        self.sql("DELETE FROM workspaces")
        self.assertEqual(self.one("SELECT count(*) FROM rows_fts WHERE rows_fts MATCH '江河'"), 0)
        self.check_integrity()

    def test_publish_isolation_and_recovery(self):
        a = self.stage("云岚")
        self.assertEqual(self.search("云岚"), 0)
        self.reject("UPDATE files SET active_version_id=? WHERE id=1", a)
        self.publish(a)
        self.assertEqual(self.search("云岚"), 1)
        self.reject("UPDATE files SET active_version_id=? WHERE id=2", a)
        self.reject("UPDATE file_versions SET state='retired' WHERE id=?", a)
        self.reject("UPDATE file_versions SET file_id=2 WHERE id=?", a)
        self.reject("DELETE FROM file_versions WHERE id=?", a)
        self.reject("UPDATE rows SET tokens='坏'")
        self.capture("pin")
        self.capture("collection")
        b = self.stage("新值")
        self.assertEqual((self.search("新值"), self.search("云岚")), (0, 1))
        with closing(sqlite3.connect(self.db)) as reader:
            reader.execute("BEGIN")
            self.assertEqual(reader.execute("SELECT version_id FROM active_rows").fetchone(), (a,))
            self.publish(b, a)
            self.assertEqual((self.search("新值"), self.search("云岚")), (1, 0))
            self.assertEqual(reader.execute("SELECT version_id FROM active_rows").fetchone(), (a,))
        self.sql("DELETE FROM file_versions WHERE state='retired'")
        self.assertEqual(self.one("SELECT count(*) FROM rows_fts WHERE rows_fts MATCH '云岚'"), 0)
        self.sql("UPDATE workspaces SET state='offline'")
        self.assertEqual((self.search("新值"), self.one("SELECT workspace_state FROM active_rows")), (1, "offline"))
        self.sql("UPDATE workspaces SET state='online'")
        self.sql("UPDATE files SET state='error' WHERE id=1")
        self.assertEqual((self.search("新值"), self.one("SELECT file_state FROM active_rows")), (1, "error"))
        self.sql("UPDATE files SET state='missing' WHERE id=1")
        self.assertEqual((self.search("新值"), self.one("SELECT count(*) FROM published_rows")), (0, 1))
        self.sql("UPDATE workspaces SET enabled=0")
        self.assertEqual(self.one("SELECT count(*) FROM published_rows"), 0)
        self.sql("DELETE FROM workspaces")
        for table in ("files", "file_versions", "sheets", "rows", "rows_fts"):
            self.assertEqual(self.one("SELECT count(*) FROM " + table), 0, table)
        self.assertEqual(self.one("SELECT count(*) FROM snapshots WHERE json_array_length(matched_keywords_json)=2"), 2)
        self.check_integrity()

    def test_side_by_side_blocks(self):
        v = self.stage("云岚")
        insert_block = """INSERT INTO sheets(version_id,sheet_name,block_key,first_column_num,
                          last_column_num,header_row_num,header_depth,last_row_num,key_columns_json,
                          headers_json,schema_hash)
                          VALUES (?,'合同',?,?,?,4,1,6,'["order","line"]','["订单号","行号"]','B')"""
        right = self.sql(insert_block, v, "right", 4, 5).lastrowid
        self.reject(insert_block, v, "overlap", 2, 3)
        self.reject(insert_block, v, "right", 7, 8)
        self.reject(insert_block, v, "", 7, 8)
        insert_row = """INSERT INTO rows(sheet_id,excel_row_num,values_json,business_key,row_digest,tokens)
                        VALUES (?,?,?,?,'digest','001 02')"""
        key = '["001","02"]'
        self.reject(insert_row, right, 4, key, key)
        self.reject(insert_row, right, 5, key, '["001"]')
        self.reject(insert_row, right, 5, '["001"]', key)
        self.sql(insert_row, right, 5, key, key)
        self.reject(insert_row, right, 5, key, key)
        rules = [("left", "A3:B6", 3, 2, ["contract"]), ("right", "D4:E6", 4, 1, ["order", "line"])]
        insert_rule = """INSERT INTO sheet_rules VALUES ('a','合同',?,?,1)
                         ON CONFLICT(path_key,sheet_name,block_key)
                         DO UPDATE SET rules_json=excluded.rules_json"""
        for block, rect, start, depth, cols in rules:
            body = dict(blockKey=block, rangeA1=rect, headerRowNum=start, headerDepth=depth, businessKeyColumns=cols)
            self.sql(insert_rule, block, json.dumps(body))
        self.reject(insert_rule, "left", json.dumps(body))
        self.publish(v)
        self.assertEqual(self.search("001"), 2)
        self.assertEqual(self.search("云岚"), 1)
        self.reject(insert_row, right, 6, key, key)
        self.reject(insert_block, v, "new", 7, 8)
        rows = self.sql("""SELECT block_key,excel_row_num,first_column_num,header_depth,business_key
                           FROM active_rows ORDER BY first_column_num""").fetchall()
        self.assertEqual(rows, [("left", 5, 1, 2, '["001"]'), ("right", 5, 4, 1, key)])
        for kind in ("pin", "collection"):
            self.capture(kind)
            with self.assertRaises(sqlite3.IntegrityError):
                self.capture(kind)
        self.assertEqual(self.one("SELECT count(*) FROM snapshots"), 4)
        with closing(sqlite3.connect(self.db)) as reader:
            persisted = reader.execute("SELECT rules_json FROM sheet_rules ORDER BY block_key").fetchall()
            self.assertEqual([json.loads(row[0])["businessKeyColumns"] for row in persisted],
                             [["contract"], ["order", "line"]])
        self.check_integrity()

    def test_per_library_last_mode(self):
        sql = "SELECT last_batch_mode FROM app_meta"
        self.assertEqual(self.one(sql), "lookup")
        self.reject("UPDATE app_meta SET last_batch_mode='other'")
        with self.c:
            self.sql("UPDATE app_meta SET last_batch_mode='reconcile'")
        with closing(sqlite3.connect(self.db)) as reader, closing(sqlite3.connect(":memory:")) as fresh:
            fresh.executescript(SCHEMA)
            self.assertEqual(reader.execute(sql).fetchone(), ("reconcile",))
            self.assertEqual(fresh.execute(sql).fetchone(), ("lookup",))
        with self.c:
            self.sql("UPDATE app_meta SET last_batch_mode='lookup'")
        with closing(sqlite3.connect(self.db)) as reader:
            self.assertEqual(reader.execute(sql).fetchone(), ("lookup",))

    def test_protected_source(self):
        self.publish(self.stage("公开"))
        self.capture("pin")
        self.stage("未发布")
        self.reject("UPDATE files SET state='protected' WHERE id=1")
        with self.c:
            self.sql("UPDATE files SET state='protected',active_version_id=NULL WHERE id=1")
            self.sql("UPDATE app_meta SET revision=revision+1")
        for table in ("file_versions", "rows", "rows_fts", "active_rows", "published_rows"):
            self.assertEqual(self.one("SELECT count(*) FROM " + table), 0, table)
        self.assertEqual(self.one("SELECT count(*) FROM snapshots"), 1)
        self.reject("INSERT INTO file_versions(file_id,mtime_ns,size_bytes,built_ms) VALUES(1,1,1,1)")
        self.reject("INSERT INTO sheet_rules VALUES ('a','合同','left',?,1)",
                    json.dumps({"blockKey": "left", "businessKeyColumns": []}))
        self.reject("UPDATE snapshots SET values_json='[\"001\",\"新值\"]'")
        self.reject("""INSERT INTO snapshots(kind,group_name,dedup_key,path_key,file_path,sheet_name,
                       block_key,excel_row_num,first_column_num,row_digest,schema_hash,headers_json,
                       values_json,captured_ms,updated_ms)
                       VALUES('pin','新组','k','a','a','合同','right',5,4,'digest','A','[]','[]',1,1)""")
        self.sql("UPDATE snapshots SET note='留作核对'")
        self.check_integrity()


if __name__ == "__main__":
    print("SQLite", sqlite3.sqlite_version)
    if sqlite3.sqlite_version_info < (3, 43, 0):
        raise SystemExit("Schema verification requires SQLite 3.43+ with FTS5 contentless_delete")
    unittest.main(verbosity=2)

//! A miniature version of the seven review sheets. Always query a real index.
use super::{parse, Block};
use crate::engine::{command, init, sync};
use rust_xlsxwriter::{Format, Workbook};
use serde_json::{json, Value};
use std::{error::Error, fs, path::PathBuf};

type Test<T = ()> = Result<T, Box<dyn Error>>;
struct Fixture {
    _temp: tempfile::TempDir,
    db: PathBuf,
    blocks: Vec<Block>,
}
impl Fixture {
    fn from(mut book: Workbook) -> Test<Self> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("表头识别");
        fs::create_dir(&dir)?;
        let path = dir.join("多表头.xlsx");
        book.save(&path)?;
        let blocks = parse(&path)?;
        let db = temp.path().join("index.db");
        init(&db)?;
        sync(&db, Some(&dir), |_, _, _| {})?;
        Ok(Self {
            _temp: temp,
            db,
            blocks,
        })
    }
    fn find(&self, query: &str) -> Test<Vec<Value>> {
        Ok(
            command(&self.db, "search", json!({"query":query}))?["items"]
                .as_array()
                .unwrap()
                .clone(),
        )
    }
    fn row(&self, query: &str, sheet: &str, n: usize) -> Test {
        let found = self.find(query)?;
        assert_eq!(found.len(), 1, "{query}");
        assert_eq!(found[0]["sheet"], sheet);
        assert_eq!(found[0]["row"], n);
        Ok(())
    }
}

#[test]
fn f01_blank_in_employee_list_is_not_a_new_header_but_real_blocks_split() -> Test {
    let mut b = Workbook::new();
    let times = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
    let t = b.add_worksheet().set_name("名单")?;
    t.write_row(0, 0, ["姓名", "部门", "状态", "入职时间"])?;
    for (i, person) in [(1, "张三"), (2, "李四"), (4, "王五"), (5, "赵六")] {
        t.write_row(i, 0, [person, "销售部", "在职"])?
            .write_number_with_format(i, 3, 46036.35 + i as f64, &times)?;
    }
    b.add_worksheet()
        .set_name("名单纯文本")?
        .write_row(0, 0, ["姓名", "区域", "岗位"])?
        .write_row(1, 0, ["童武", "华南", "售前"])?
        .write_row(2, 0, ["时扬", "华北", "客户经理"])?
        .write_row(4, 0, ["肖琪", "华中", "销售"])?
        .write_row(5, 0, ["李达", "华东", "客户经理"])?;
    b.add_worksheet()
        .set_name("真双表")?
        .write_row(0, 0, ["姓名", "区域"])?
        .write_row(1, 0, ["小李", "华南"])?
        .write_row(3, 0, ["合同号", "客户"])?
        .write_row(4, 0, ["HT-001", "云岚科技"])?;
    let data = Fixture::from(b)?;
    assert_eq!(data.blocks.len(), 4);
    for (sheet, names) in [
        ("名单", ["张三", "李四", "王五", "赵六"]),
        ("名单纯文本", ["童武", "时扬", "肖琪", "李达"]),
    ] {
        for (n, name) in [2, 3, 5, 6].into_iter().zip(names) {
            data.row(&format!("姓名:{name}"), sheet, n)?;
        }
    }
    assert_eq!(data.blocks[1].meta["warnings"].as_array().unwrap().len(), 1);
    data.row("客户:云岚", "真双表", 5)
}

#[test]
fn f01_repeated_record_or_empty_date_after_gap_stays_data() -> Test {
    let mut b = Workbook::new();
    b.add_worksheet()
        .set_name("重复登记")?
        .write_row(0, 0, ["姓名", "区域", "完成日期"])?
        .write_row(1, 0, ["罗正", "华南"])?
        .write_row(3, 0, ["罗正", "华南"])?
        .write_row(4, 0, ["孙青", "华中", "2026-07-12"])?
        .write_row(6, 0, ["吴安", "华东"])?
        .write_row(7, 0, ["陈希", "华中", "2026-08-12"])?;
    let data = Fixture::from(b)?;
    assert_eq!(data.blocks.len(), 1);
    assert_eq!(data.find("姓名:罗正")?.len(), 2);
    data.row("姓名:吴安", "重复登记", 7)?;
    data.row("姓名:陈希", "重复登记", 8)
}

#[test]
fn f02_time_axes_keep_the_first_store_and_period_headers() -> Test {
    let mut b = Workbook::new();
    let date = Format::new().set_num_format("yyyy-mm-dd");
    for (sheet, store) in [("日期", "朝阳店"), ("年份", "一店"), ("月份", "京东店")] {
        let t = b.add_worksheet().set_name(sheet)?;
        t.write_string(0, 0, "门店")?;
        for i in 1..=3 {
            match sheet {
                "日期" => t.write_number_with_format(0, i, 46022. + i as f64, &date)?,
                "年份" => t.write_number(0, i, 2023. + i as f64)?,
                _ => t.write_string(0, i, format!("{i}月"))?,
            };
        }
        t.write_row(1, 0, [store, "营业", "装修", "休息"])?
            .write_row(2, 0, ["静安店", "正常", "35", "42"])?;
    }
    let data = Fixture::from(b)?;
    for ((sheet, store, col), block) in [
        ("日期", "朝阳店", "2026-01-01"),
        ("年份", "一店", "2024"),
        ("月份", "京东店", "1月"),
    ]
    .into_iter()
    .zip(&data.blocks)
    {
        data.row(&format!("门店:{store}"), sheet, 2)?;
        assert_eq!(block.header_row, 1);
        assert_eq!(block.headers[1], col);
        assert_eq!(block.rows.len(), 2);
    }
    Ok(())
}

#[test]
fn f03_preparer_and_reviewer_are_metadata_not_fields() -> Test {
    let mut b = Workbook::new();
    b.add_worksheet()
        .set_name("制表人")?
        .write_row(0, 0, ["制表人", "张三", "审核人", "李四"])?
        .write_row(1, 0, ["编号", "客户", "金额", "日期"])?
        .write_row(2, 0, ["001234", "云岚科技", "120000", "2026-01-14"])?;
    b.add_worksheet()
        .set_name("合同")?
        .write_row(0, 0, ["合同号", "金额"])?
        .write_row(1, 0, ["HT-123", "120000"])?;
    let data = Fixture::from(b)?;
    assert_eq!(data.blocks[0].header_row, 2);
    assert_eq!(data.blocks[0].rows.len(), 1);
    assert_eq!(data.find("金额:120000")?.len(), 2);
    assert!(data.find("金额")?.is_empty());
    Ok(())
}

#[test]
fn f04_long_numeric_ids_warn_independent_of_style_and_text_stays_exact() -> Test {
    let mut b = Workbook::new();
    let t = b.add_worksheet().set_name("编号")?;
    t.write_row(0, 0, ["客户", "订单号"])?;
    for (i, fmt) in ["General", "@", "000000000000000000"]
        .into_iter()
        .enumerate()
    {
        t.write_string(i as u32 + 1, 0, "数字客户")?
            .write_number_with_format(
                i as u32 + 1,
                1,
                123456789012345700.,
                &Format::new().set_num_format(fmt),
            )?;
    }
    t.write_row(4, 0, ["真实文本", "123456789012345678"])?
        .write_string(5, 0, "补零短号")?
        .write_number_with_format(
            5,
            1,
            42.,
            &Format::new().set_num_format("000000000000000000"),
        )?;
    let data = Fixture::from(b)?;
    data.row("123456789012345678", "编号", 5)?;
    let hits = data.find("客户:数字客户")?;
    assert_eq!(hits.len(), 3);
    for h in hits {
        let prefix = format!("B{} ", h["row"]);
        assert!(h["meta"]["warnings"][0]
            .as_str()
            .is_some_and(|s| s.starts_with(&prefix) && s.contains("15 位")));
    }
    for n in [5, 6] {
        assert!(data.blocks[0].row_meta[&n]["warnings"].is_null())
    }
    assert_eq!(data.blocks[0].rows[4].1[1], "000000000000000042");
    Ok(())
}

#[test]
fn f05_wide_sibling_group_spans_all_children_while_lone_banner_is_ignored() -> Test {
    let mut b = Workbook::new();
    let t = b.add_worksheet().set_name("合同")?;
    t.merge_range(0, 0, 0, 4, "季度汇总", &Format::new())?
        .merge_range(1, 0, 1, 3, "合同信息", &Format::new())?
        .write_string(1, 4, "备注")?
        .write_row(2, 0, ["合同号", "客户", "签约日期", "金额", "说明"])?
        .write_row(3, 0, ["HT001", "云岚科技", "2026-01-14", "120000", "首单"])?;
    let data = Fixture::from(b)?;
    let block = &data.blocks[0];
    assert_eq!((block.header_row, block.depth), (2, 2));
    assert_eq!(
        block.headers,
        [
            "合同信息 / 合同号",
            "合同信息 / 客户",
            "合同信息 / 签约日期",
            "合同信息 / 金额",
            "备注 / 说明"
        ]
    );
    data.row("合同信息:云岚科技", "合同", 4)?;
    assert!(data.find("合同信息:首单")?.is_empty());
    Ok(())
}

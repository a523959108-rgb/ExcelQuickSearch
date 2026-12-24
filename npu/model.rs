//! Shared by the synthetic trainer and the desktop. Only header text is required.
use std::collections::HashSet;

#[path = "opportunity.rs"]
mod opportunity;
use self::opportunity::Opportunity;

pub const D: usize = 16;
pub const W: usize = D * D + D + D + 1;
pub type Features = [f32; D];

const CODE: u8 = 1;
const NAME: u8 = 2;
const BOTH: u8 = CODE | NAME;

#[derive(Debug)]
pub struct Header {
    raw: String,
    stem: String,
    kind: u8,
}

impl Header {
    pub fn new(s: &str) -> Self {
        let raw: String = s
            .chars()
            .map(|ch| match ch {
                '！'..='～' => char::from_u32(ch as u32 - 0xfee0).unwrap(),
                c => c,
            })
            .filter(|ch| ch.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        if let Some(field) = opportunity::parse(&raw) {
            let kind = match field {
                Opportunity::Code => CODE,
                Opportunity::Name => NAME,
                Opportunity::CodeName | Opportunity::NameCode => BOTH,
            };
            // Keep the original text feature so exact names outrank aliases.
            return Self {
                raw,
                stem: "机会点".into(),
                kind,
            };
        }
        let mut text = raw.as_str();
        let mut kind = 0;
        for (ty, words) in [
            (
                BOTH,
                &[
                    "编码名称",
                    "名称编码",
                    "编号名称",
                    "名称编号",
                    "代码名称",
                    "名称代码",
                    "编码名",
                    "编名称",
                    "编名",
                    "idname",
                    "nameid",
                    "codename",
                    "namecode",
                ][..],
            ),
            (
                CODE,
                &["编号", "编码", "代码", "id", "code", "number", "号"],
            ),
            (NAME, &["全称", "名称", "姓名", "name", "名"]),
            (4, &["负责人", "责任人", "owner"]),
            (8, &["日期", "date"]),
            (16, &["金额", "amount"]),
        ] {
            if let Some(stem) = words.iter().find_map(|suffix| text.strip_suffix(*suffix)) {
                text = stem;
                kind = ty;
                break;
            }
        }
        // Preserve the distinction between an object's name, ID and owner.
        let stem = match text {
            "商机" | "机会" | "opportunity" => "机会点",
            "客户单位" | "企业" | "公司" | "client" | "customer" => "客户",
            "合同单" | "contract" => "合同",
            "order" | "订单单" => "订单",
            "产品" | "商品" | "product" => "产品",
            "项目" | "project" => "项目",
            "分区" | "大区" | "region" | "区域" => "区域",
            "部门" | "department" => "部门",
            "employee" | "人员" | "职员" => "员工",
            _ => text,
        }
        .to_owned();
        Self { raw, stem, kind }
    }
    pub fn features(&self, b: &Self) -> Features {
        let (a, c) = (&self.raw, &b.raw);
        let (x, y) = (&self.stem, &b.stem);
        let typed = self.kind != 0 && b.kind != 0;
        let (nx, ny) = (x.chars().count(), y.chars().count());
        let both = !x.is_empty() && !y.is_empty();
        let flag = |v: bool| if v { 1. } else { 0. };
        [
            flag(a == c && !a.is_empty()),
            flag(x == y && self.kind == b.kind && (both || typed)),
            flag(x == y && both),
            flag(self.kind == b.kind && typed),
            flag(self.kind & b.kind != 0),
            flag(typed && self.kind & b.kind == 0),
            flag((self.kind == 0) != (b.kind == 0)),
            flag(self.kind | b.kind == NAME),
            dice(x, y, 1),
            dice(x, y, 2),
            dice(a, c, 1),
            dice(a, c, 2),
            flag(both && (x.contains(y) || y.contains(x))),
            flag(both && x.chars().next() == y.chars().next()),
            flag(both && x.chars().last() == y.chars().last()),
            nx.min(ny) as f32 / nx.max(ny).max(1) as f32,
        ]
    }
}
fn dice(a: &str, b: &str, n: usize) -> f32 {
    let a: Vec<_> = a.chars().collect();
    let b: Vec<_> = b.chars().collect();
    let x: HashSet<_> = a.windows(n).collect();
    let y: HashSet<_> = b.windows(n).collect();
    2. * x.intersection(&y).count() as f32 / (x.len() + y.len()).max(1) as f32
}

pub fn why(f: &Features) -> &'static str {
    if f[0] > 0. {
        "表头一致"
    } else if f[1] > 0. {
        "同类字段或常用别名"
    } else if f[2] > 0. && f[4] > 0. {
        "同一对象，编码或名称对应"
    } else if f[2] > 0. {
        "业务对象相同，请核对字段含义"
    } else {
        "表头文字相近，请核对"
    }
}

pub fn forward(x: &Features, w: &[f32; W]) -> ([f32; D], f32) {
    let mut h = [0.; D];
    let mut logit = w[W - 1];
    for j in 0..D {
        let mut sum = w[D * D + j];
        for i in 0..D {
            sum += w[j * D + i] * x[i]
        }
        h[j] = sum.max(0.);
        logit += h[j] * w[D * D + D + j];
    }
    (h, 1. / (1. + (-logit).exp()))
}

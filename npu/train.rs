//! Rebuild with: rustc -O npu/train.rs -o train && ./train > npu/weights.inc
//! Deterministic synthetic pairs. No files, examples or telemetry from users.
#[allow(dead_code)]
mod model;
use model::*;

fn main() {
    let mut samples = vec![];
    let groups = [
        ("机会点", "商机"),
        ("客户", "公司"),
        ("项目", "project"),
        ("员工", "职员"),
        ("客户合同", "客户合同"),
        ("销售订单", "销售订单"),
        ("订单", "order"),
        ("部门", "department"),
        ("产品", "商品"),
        ("合同", "contract"),
    ];
    let suffixes = [
        "编码",
        "ID",
        "编/名称",
        "名称",
        "全称",
        "负责人",
        "金额",
        "",
    ];
    for (i, (a, alias)) in groups.iter().enumerate() {
        for (j, sa) in suffixes.iter().enumerate() {
            let x = Header::new(&format!("{a}{sa}"));
            for (k, sb) in suffixes.iter().enumerate() {
                let target = if j == k {
                    0.99
                } else if j <= 1 && k <= 1 || [3, 4].contains(&j) && [3, 4].contains(&k) {
                    0.97
                } else if j == 2 && k <= 4 || k == 2 && j <= 4 {
                    0.9
                } else if j == 7 && [3, 4].contains(&k) || k == 7 && [3, 4].contains(&j) {
                    0.76
                } else {
                    0.025
                };
                for base in [a, alias] {
                    samples.push((x.features(&Header::new(&format!("{base}{sb}"))), target));
                }
                let other = groups[(i + 1 + k) % groups.len()].0;
                samples.push((x.features(&Header::new(&format!("{other}{sb}"))), 0.01));
            }
            for other in [
                format!("旧{a}{sa}"),
                format!("关联{a}{sa}"),
                sa.to_string(),
                format!("其他{sa}"),
            ] {
                samples.push((x.features(&Header::new(&other)), 0.02));
            }
        }
    }
    for (a, b) in [
        ("区域", "分区"),
        ("编码", "ID"),
        ("负责人", "owner"),
        ("金额", "金额"),
        ("日期", "date"),
        ("状态", "状态"),
    ] {
        for _ in 0..24 {
            samples.push((Header::new(a).features(&Header::new(b)), 0.98))
        }
    }
    let mut seed = 9929u32;
    let mut rand = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed
    };
    let mut w = [0.; W];
    for value in &mut w {
        *value = (rand() as f32 / u32::MAX as f32 - 0.5) * 0.8;
    }
    // Shuffled SGD on binary cross-entropy with soft labels.
    for epoch in 0..35 {
        let lr = 0.025 / (1. + epoch as f32 * 0.12);
        for i in (1..samples.len()).rev() {
            samples.swap(i, rand() as usize % (i + 1))
        }
        for (x, y) in &samples {
            let (h, p) = forward(x, &w);
            let d = lr * (p - y);
            for j in 0..D {
                if h[j] > 0. {
                    let dh = d * w[D * D + D + j];
                    w[D * D + D + j] -= d * h[j];
                    w[D * D + j] -= dh;
                    for i in 0..D {
                        w[j * D + i] -= dh * x[i];
                    }
                }
            }
            w[W - 1] -= d;
        }
    }
    for row in w.chunks(8) {
        for v in row {
            print!("{v:.9},")
        }
        println!();
    }
}

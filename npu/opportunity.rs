//! Closed set of opportunity labels shared by model features and actual joins.
//! Inputs are lowercase, width-folded header text. Never strip CRM or arbitrary
//! qualifiers from cell values, manual mappings, or other business objects.
#[derive(Clone, Copy)]
pub enum Opportunity {
    Code,
    Name,
    CodeName,
    NameCode,
}

fn subject(label: &str) -> Option<&str> {
    let label = label.strip_prefix("crm").unwrap_or(label);
    ["机会点", "机会", "商机", "opportunity"]
        .iter()
        .find_map(|word| label.strip_prefix(word))
}

fn role(label: &str) -> Option<(bool, &str)> {
    for word in ["编码", "编号", "代码", "编", "id", "code", "number"] {
        if let Some(rest) = label.strip_prefix(word) {
            return Some((true, rest));
        }
    }
    ["名称", "全称", "名", "name"]
        .iter()
        .find_map(|word| label.strip_prefix(word).map(|rest| (false, rest)))
}

pub fn parse(label: &str) -> Option<Opportunity> {
    // The model already compacts punctuation. Linked headers may still contain
    // separators from merged headers, CRM wrappers or zero-width characters.
    let compact;
    let label = if label.chars().all(char::is_alphanumeric) {
        label
    } else {
        compact = label
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>();
        &compact
    };
    let label = label.strip_suffix("crm").unwrap_or(label);
    let (code, rest) = role(subject(label)?)?;
    if rest.is_empty() {
        return Some(if code {
            Opportunity::Code
        } else {
            Opportunity::Name
        });
    }
    // 机会点编/名称 and 机会点编码/机会点名称 are equivalent, but
    // 机会点名称/项目编码 must never become an opportunity key.
    let (second_code, tail) = role(subject(rest).unwrap_or(rest))?;
    if code == second_code || !tail.is_empty() {
        return None;
    }
    Some(if code {
        Opportunity::CodeName
    } else {
        Opportunity::NameCode
    })
}

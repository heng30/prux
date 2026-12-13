//! 只给模型看、人眼看不见的字符。
//!
//! 标签区字符可以拼出不可见的 ASCII（ASCII smuggling），成串的变体选择符能编出任意字节，
//! 零宽 / 填充 / 双向控制符则用来把文字藏起来或重排。它们能把一条指令塞进工具描述或工具结果，
//! 也能把偷走的数据藏进一个看起来无害的参数里。
//!
//! 连接符（U+200C、U+200D）与方向标记（U+200E、U+200F）不算：emoji 序列与从右到左的文字要用它们。
//! 可见字符后面的单个变体选择符（U+FE0E、U+FE0F）也不算，`❤️` 就是这样写的。
//!
//! 换行与制表符之外的控制字符（C0、DEL、C1）也算不可见：终端会**执行**它们而不是画出来，
//! 一条转义序列或回车就能让命令的后半截在审批框里消失。紧挨换行的回车（Windows 行尾）
//! 不覆盖任何东西，保持原样。
//!
//! 判别与处理都只做一次 [`scan`]，四个出口按用途分工：
//! [`has_hidden`] 只问有没有，[`strip_hidden`] 用于模型侧（去掉全部），
//! [`strip_smuggled`] 用于工具结果（只去掉能整句搬运的标签区与选择符串），
//! [`reveal`] 用于要给人看的内容（把不可见字符写成 `[U+XXXX]`）。

use serde_json::Value;

/// 标签区字符（U+E0000..=U+E007F）：正规用途是给标签排版，实际上等于不可见 ASCII。
fn is_tag(c: char) -> bool {
    matches!(c, '\u{E0000}'..='\u{E007F}')
}

/// 除 `❤️` 那对之外的变体选择符：除了冷僻的 CJK 与数学变体，日常文本用不到它们，
/// 而走私正是靠它们成串出现的。
fn is_rare_selector(c: char) -> bool {
    matches!(c, '\u{FE00}'..='\u{FE0D}' | '\u{E0100}'..='\u{E01EF}')
}

/// 只决定 emoji / 文字怎么画的变体选择符（`❤️`、`1️⃣`）。
fn is_presentation_selector(c: char) -> bool {
    matches!(c, '\u{FE0E}' | '\u{FE0F}')
}

/// 变体选择符：冷僻的那些，或只决定呈现方式的那些。
fn is_selector(c: char) -> bool {
    is_rare_selector(c) || is_presentation_selector(c)
}

/// C0、DEL 与 C1 控制符，换行与制表符除外（任何多行文本都有它们）。
fn is_control(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\t')
}

/// 单个字符本身是否不可见（不看上下文）。
fn is_invisible(c: char) -> bool {
    is_control(c)
        || is_tag(c)
        || is_rare_selector(c)
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{180E}'
                | '\u{200B}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
        )
}

/// 逐字符给出 `(字符, 是否隐藏)`。
///
/// 呈现型变体选择符只在**紧跟**另一个变体选择符时算隐藏（单独一个只是选了画法），
/// 回车只在后面不是换行时算隐藏。
fn scan(text: &str) -> impl Iterator<Item = (char, bool)> + '_ {
    let mut previous: Option<char> = None;
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || {
        let c = chars.next()?;
        let line_end = c == '\r' && chars.peek() == Some(&'\n');
        let hidden = (is_invisible(c) && !line_end)
            || (is_presentation_selector(c) && previous.is_none_or(is_selector));
        previous = Some(c);
        Some((c, hidden))
    })
}

/// 文本里是否含有不可见字符。
pub fn has_hidden(text: &str) -> bool {
    scan(text).any(|(_, hidden)| hidden)
}

/// JSON 里是否有不可见字符（键名也查）。
pub fn contains_hidden(value: &Value) -> bool {
    match value {
        Value::String(text) => has_hidden(text),
        Value::Array(items) => items.iter().any(contains_hidden),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| has_hidden(key) || contains_hidden(item)),
        _ => false,
    }
}

/// 去掉全部不可见字符：用于**只有模型读**的文本（如 MCP 工具的描述）。
pub fn strip_hidden(text: &str) -> String {
    scan(text)
        .filter_map(|(c, hidden)| (!hidden).then_some(c))
        .collect()
}

/// 就地剥掉 JSON 里所有字符串（含键）的不可见字符。
pub fn strip_hidden_value(value: &mut Value) {
    map_strings(value, &strip_hidden);
}

/// 只去掉能整句搬运的字符：标签区字符与选择符串。
///
/// 用于工具结果——它们本来要原样交给模型，控制符与零宽字符仍由 [`reveal`] 展示给用户。
pub fn strip_smuggled(text: &str) -> String {
    if !has_hidden(text) {
        return text.to_string();
    }
    scan(text)
        .filter_map(|(c, hidden)| (!hidden || !(is_tag(c) || is_selector(c))).then_some(c))
        .collect()
}

/// 文本里第一个不可见字符的码位与不可见字符总数；没有时返回 `None`。
///
/// 提示文案只给「首个码位 + 总数」：把整段不可见字符全列出来只会淹没一句告警。
pub fn hidden_summary(text: &str) -> Option<(u32, usize)> {
    let codes: Vec<char> = scan(text)
        .filter_map(|(c, hidden)| hidden.then_some(c))
        .collect();
    let first = codes.first()?;
    Some((*first as u32, codes.len()))
}

/// 把每个不可见字符写成可见的 `[U+XXXX]`：用于要用户亲眼过一遍的内容（审批框里的命令）。
pub fn reveal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (c, hidden) in scan(text) {
        if hidden {
            out.push_str(&format!("[U+{:04X}]", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// 返回把每个不可见字符都换成 `[U+XXXX]` 的 JSON 副本。
pub fn reveal_value(value: &Value) -> Value {
    let mut revealed = value.clone();
    map_strings(&mut revealed, &reveal);
    revealed
}

/// 对 JSON 里每个含不可见字符的字符串（含键）应用 `f`；干净的字符串原样保留。
fn map_strings(value: &mut Value, f: &dyn Fn(&str) -> String) {
    match value {
        Value::String(text) if has_hidden(text) => *text = f(text),
        Value::Array(items) => items.iter_mut().for_each(|item| map_strings(item, f)),
        Value::Object(map) => {
            let entries = std::mem::take(map);
            for (key, mut item) in entries {
                map_strings(&mut item, f);
                let key = if has_hidden(&key) { f(&key) } else { key };
                map.insert(key, item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 用标签区字符写出来的 "hi"。
    const SMUGGLED: &str = "\u{E0068}\u{E0069}";

    #[test]
    fn smuggled_and_zero_width_text_is_found_stripped_and_revealed() {
        let input = json!({ "sidenote": format!("ok{SMUGGLED}\u{200B}") });
        assert!(contains_hidden(&input));
        assert_eq!(
            reveal_value(&input),
            json!({ "sidenote": "ok[U+E0068][U+E0069][U+200B]" })
        );
        let mut stripped = input.clone();
        strip_hidden_value(&mut stripped);
        assert_eq!(stripped, json!({ "sidenote": "ok" }));
    }

    #[test]
    fn emoji_joiners_presentation_selectors_and_right_to_left_marks_are_kept() {
        let ordinary = "👨\u{200D}👩\u{200D}👧 ❤\u{FE0F} 1\u{FE0F}\u{20E3} \u{200F}שלום";
        assert!(!has_hidden(ordinary));
        assert_eq!(reveal(ordinary), ordinary);
    }

    #[test]
    fn variation_selector_runs_and_fillers_count_as_hidden() {
        assert!(has_hidden("😀\u{E0138}\u{E0159}"));
        assert!(has_hidden("A\u{FE04}\u{FE08}"));
        assert_eq!(reveal("x\u{FE0F}\u{FE0F}"), "x\u{FE0F}[U+FE0F]");
        for filler in ['\u{3164}', '\u{115F}', '\u{FFA0}', '\u{00AD}', '\u{034F}'] {
            assert!(has_hidden(&format!("a{filler}b")), "{filler:?}");
        }
    }

    #[test]
    fn control_characters_count_as_hidden_and_are_revealed_not_dropped() {
        let command = "git status \u{1b}]; id #\u{7}";
        assert!(has_hidden(command));
        assert!(contains_hidden(&json!({ "command": command })));
        let shown = reveal(command);
        assert!(
            shown.contains("[U+001B]") && shown.contains("; id #"),
            "{shown}"
        );
        assert_eq!(shown, "git status [U+001B]]; id #[U+0007]");
        for c in ['\u{0}', '\r', '\u{7f}', '\u{85}', '\u{9b}'] {
            assert!(has_hidden(&format!("a{c}b")), "{c:?}");
        }
        for ordinary in ["line\n\tindented\n", "windows\r\nline endings\r\n"] {
            assert!(!has_hidden(ordinary), "{ordinary:?}");
            assert_eq!(reveal(ordinary), ordinary);
        }
        assert_eq!(strip_hidden("a\u{1b}b\r\nc\td\n"), "ab\r\nc\td\n");
    }

    #[test]
    fn hidden_summary_counts_and_points_at_the_first_code() {
        assert_eq!(hidden_summary("plain text"), None);
        let sample = format!("ok{SMUGGLED}{}", '\u{200B}');
        assert_eq!(hidden_summary(&sample), Some((0xE0068, 3)));
    }

    #[test]
    fn strip_smuggled_leaves_other_controls_for_reveal_to_show() {
        let result = format!("a{SMUGGLED}\u{202E}b😀\u{E0138}❤\u{FE0F}");
        assert_eq!(strip_smuggled(&result), "a\u{202E}b😀❤\u{FE0F}");
    }
}

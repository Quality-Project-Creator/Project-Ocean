//! The briefing a sub-agent's first message is assembled from.
//!
//! Adapted from `MiniMax-AI/minimax-code` (MIT), the `task` tool's `prompt`
//! description: "objective and why, relevant facts and ruled-out paths, scope
//! and file ownership, constraints and out-of-scope actions, deliverable,
//! acceptance criteria, and desired response format and length". A child does
//! not inherit the parent's context, so every element it needs has to be here.

use serde::{Deserialize, Serialize};

/// Rendered in place of a field nobody filled, so an empty element reads as
/// "not supplied" instead of disappearing from the message.
pub const BRIEFING_PLACEHOLDER: &str = "（未提供）";

/// The eight briefing elements, kept as separate fields so the orchestrator
/// cannot silently drop one.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Briefing {
    pub objective: String,
    pub why: String,
    pub facts: String,
    pub ruled_out: String,
    /// Paths this agent owns; the write lock is granted from the same list.
    pub scope_and_ownership: Vec<String>,
    pub constraints: String,
    pub out_of_scope: String,
    pub deliverable: String,
    pub acceptance: String,
    pub response_format: String,
}

/// Render `briefing` as the labelled sections a child agent receives, in the
/// fixed order every prompt documents.
pub fn render_briefing(briefing: &Briefing) -> String {
    let mut out = String::new();
    section(
        &mut out,
        "目标与原因",
        &[("目标", &briefing.objective), ("原因", &briefing.why)],
    );
    section(
        &mut out,
        "相关事实与已排除路径",
        &[
            ("相关事实", &briefing.facts),
            ("已排除路径", &briefing.ruled_out),
        ],
    );
    list_section(
        &mut out,
        "范围与文件归属",
        "文件归属",
        &briefing.scope_and_ownership,
    );
    section(
        &mut out,
        "约束与禁止动作",
        &[
            ("约束", &briefing.constraints),
            ("禁止动作", &briefing.out_of_scope),
        ],
    );
    section(&mut out, "交付物", &[("交付物", &briefing.deliverable)]);
    section(&mut out, "验收标准", &[("验收标准", &briefing.acceptance)]);
    section(
        &mut out,
        "期望的回复格式与长度",
        &[("期望的回复格式与长度", &briefing.response_format)],
    );
    out
}

fn section(out: &mut String, title: &str, fields: &[(&str, &String)]) {
    out.push_str(&format!("## {title}\n"));
    for (label, value) in fields {
        out.push_str(&format!("{label}：{}\n", value_or_placeholder(value)));
    }
    out.push('\n');
}

fn list_section(out: &mut String, title: &str, label: &str, items: &[String]) {
    out.push_str(&format!("## {title}\n"));
    let items: Vec<&String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .collect();
    if items.is_empty() {
        out.push_str(&format!("{label}：{BRIEFING_PLACEHOLDER}\n"));
    } else {
        out.push_str(&format!("{label}：\n"));
        for item in items {
            out.push_str(&format!("- {}\n", item.trim()));
        }
    }
    out.push('\n');
}

fn value_or_placeholder(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        BRIEFING_PLACEHOLDER
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn briefing() -> Briefing {
        Briefing {
            objective: "重写解析器".to_string(),
            why: "空输入会 panic".to_string(),
            facts: "src/parser.rs 是唯一入口".to_string(),
            ruled_out: "已排除：升级依赖".to_string(),
            scope_and_ownership: vec!["src/parser.rs".to_string(), "tests/parser.rs".to_string()],
            constraints: "不要新增依赖".to_string(),
            out_of_scope: "不要改动 src/ast".to_string(),
            deliverable: "通过测试的解析器".to_string(),
            acceptance: "cargo test -p ocean-core 全绿".to_string(),
            response_format: "不超过 200 字的摘要".to_string(),
        }
    }

    #[test]
    fn the_sections_come_in_the_documented_order() {
        let rendered = render_briefing(&briefing());
        let mut previous = 0;
        for title in [
            "## 目标与原因",
            "## 相关事实与已排除路径",
            "## 范围与文件归属",
            "## 约束与禁止动作",
            "## 交付物",
            "## 验收标准",
            "## 期望的回复格式与长度",
        ] {
            let at = rendered
                .find(title)
                .unwrap_or_else(|| panic!("missing section {title}"));
            assert!(at >= previous, "section {title} is out of order");
            previous = at;
        }
        assert!(rendered.contains("目标：重写解析器\n"));
        assert!(rendered.contains("原因：空输入会 panic\n"));
        assert!(rendered.contains("已排除路径：已排除：升级依赖\n"));
        assert!(rendered.contains("文件归属：\n- src/parser.rs\n- tests/parser.rs\n"));
        assert!(rendered.contains("禁止动作：不要改动 src/ast\n"));
        assert!(rendered.contains("期望的回复格式与长度：不超过 200 字的摘要\n"));
    }

    #[test]
    fn an_empty_field_becomes_an_explicit_placeholder() {
        let rendered = render_briefing(&Briefing::default());
        assert_eq!(rendered.matches(BRIEFING_PLACEHOLDER).count(), 10);
        for title in [
            "## 目标与原因",
            "## 相关事实与已排除路径",
            "## 范围与文件归属",
            "## 约束与禁止动作",
            "## 交付物",
            "## 验收标准",
            "## 期望的回复格式与长度",
        ] {
            assert!(rendered.contains(title), "missing section {title}");
        }
        assert!(rendered.contains(&format!("文件归属：{BRIEFING_PLACEHOLDER}\n")));

        // A blank string is as empty as a missing one.
        let mut blank = briefing();
        blank.acceptance = "   ".to_string();
        assert!(render_briefing(&blank).contains(&format!("验收标准：{BRIEFING_PLACEHOLDER}\n")));
    }

    #[test]
    fn rendering_is_deterministic() {
        assert_eq!(render_briefing(&briefing()), render_briefing(&briefing()));
    }
}

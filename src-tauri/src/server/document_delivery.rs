use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

static DECLINED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(不要|不用|不需要|无需|先不|别).{0,3}(写|生成|新建|创建|整理成|形成|保存)|(不需要|无需).{0,3}(文档|笔记|报告|总结)|只(在聊天中)?(回答|输出)|(don't|do not)\s+(write|create|generate|save|produce)")
        .expect("文档创建否定规则")
});

/// 只检查本轮用户的直接要求，引用、代码和一般功能咨询不构成创建授权。
pub(super) fn requested(request: &Value, capability: &str) -> bool {
    if !matches!(capability, "chat" | "immersive_reading" | "deep_research") {
        return false;
    }
    let mut fenced = false;
    request["content"]
        .as_str()
        .unwrap_or("")
        .lines()
        .fold(false, |requested, line| {
            let line = line.trim();
            if line.starts_with("```") || line.starts_with("~~~") {
                fenced = !fenced;
                return requested;
            }
            if fenced
                || line.starts_with('>')
                || line.starts_with('#')
                || line.starts_with(['“', '「', '"'])
            {
                return requested;
            }
            let line = line.to_lowercase();
            if DECLINED.is_match(&line) {
                return false;
            }
            if [
                "能不能",
                "是否",
                "支持",
                "如何",
                "怎么",
                "可以吗",
                "吗？",
                "吗?",
                "这句话",
                "can you",
                "how to",
                "is it possible",
            ]
            .iter()
            .any(|term| line.contains(term))
            {
                return requested;
            }
            let action = [
                "写",
                "生成",
                "新建",
                "创建",
                "整理成",
                "形成",
                "保存为",
                "输出一",
                "create ",
                "write ",
                "generate ",
                "save as ",
                "produce ",
            ]
            .iter()
            .any(|term| line.contains(term));
            let target = [
                "文档",
                "复习资料",
                "复习笔记",
                "学习资料",
                "总结",
                "笔记",
                "报告",
                "document",
                "study guide",
                "revision notes",
                "report",
                "summary",
            ]
            .iter()
            .any(|term| line.contains(term));
            requested || (action && target)
        })
}

pub(super) fn title(content: &str) -> String {
    content
        .lines()
        .find_map(|line| {
            let line = line.trim();
            let heading = line.trim_start_matches('#').trim();
            (line.starts_with("# ") && !heading.is_empty())
                .then(|| heading.chars().take(160).collect())
        })
        .unwrap_or_else(|| "阅读整理文档".to_string())
}

/// 流式续写先缓冲可能重复的前缀，确认边界后立即返回新增正文。
pub(super) struct ContinuationText {
    previous: String,
    pending: String,
    overlap: Option<usize>,
    emitted: usize,
}

impl ContinuationText {
    pub(super) fn new(previous: &str) -> Self {
        Self {
            previous: previous.to_string(),
            pending: String::new(),
            overlap: None,
            emitted: 0,
        }
    }

    pub(super) fn push(&mut self, text: &str, finished: bool) -> String {
        self.pending.push_str(text);
        let overlap = match self.overlap {
            Some(overlap) => overlap,
            None => {
                let Some(overlap) = continuation_overlap(&self.previous, &self.pending, finished)
                else {
                    return String::new();
                };
                self.overlap = Some(overlap);
                overlap
            }
        };
        let delta = self.pending[overlap + self.emitted..].to_string();
        self.emitted += delta.len();
        delta
    }
}

fn continuation_overlap(previous: &str, part: &str, finished: bool) -> Option<usize> {
    if previous.is_empty() {
        return Some(0);
    }
    if !finished && (previous.starts_with(part) || previous.ends_with(part)) {
        return None;
    }
    if part.starts_with(previous) {
        return Some(previous.len());
    }
    if finished && previous.ends_with(part) {
        return Some(part.len());
    }
    let tail_start = previous
        .char_indices()
        .rev()
        .nth(2048)
        .map(|(index, _)| index)
        .unwrap_or(0);
    let tail = &previous[tail_start..];
    let mut overlap = 0;
    for (index, _) in tail.char_indices() {
        let suffix = &tail[index..];
        if suffix.len() < 16 {
            continue;
        }
        if !finished && suffix.starts_with(part) {
            return None;
        }
        if part.starts_with(suffix) {
            overlap = overlap.max(suffix.len());
        }
    }
    Some(overlap)
}

/// 仅消除续写边界的重复原文，不对反斜杠、公式或 Markdown 进行反转义。
pub(super) fn append_part(content: &mut String, part: &str) -> bool {
    if !content.is_empty() {
        if let Some(suffix) = part.strip_prefix(content.as_str()) {
            if suffix.trim().is_empty() {
                return false;
            }
            content.push_str(suffix);
            return true;
        }
    }
    if part.trim().is_empty() || (!content.is_empty() && content.ends_with(part)) {
        return false;
    }
    let tail_start = content
        .char_indices()
        .rev()
        .nth(2048)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let tail = &content[tail_start..];
    let overlap = part
        .char_indices()
        .map(|(i, _)| i)
        .filter(|&i| i >= 16 && i <= tail.len())
        .filter(|&i| tail.ends_with(&part[..i]))
        .max()
        .unwrap_or(0);
    content.push_str(&part[overlap..]);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 流式续写消除完整快照或边界重复并保留公式与代码() {
        let previous = "# 资料\n\n中文边界处这是一段足够长的原始重复内容";
        for repeated in [previous, "中文边界处这是一段足够长的原始重复内容", ""]
        {
            let remaining = "\n下一节 $\\times$\n```rust\nfn main() {}\n```";
            let mut stream = ContinuationText::new(previous);
            let mut actual = String::new();
            for character in format!("{repeated}{remaining}").chars() {
                actual.push_str(&stream.push(&character.to_string(), false));
            }
            actual.push_str(&stream.push("", true));
            assert_eq!(actual, remaining, "{repeated}");
        }
    }

    #[test]
    fn 流式续写在结束前可见且完全重复不产生新增正文() {
        let mut stream = ContinuationText::new("第一段正文，");
        assert_eq!(stream.push("第二段", false), "第二段");
        assert_eq!(stream.push("正文。", false), "正文。");
        assert_eq!(stream.push("", true), "");

        let previous = "这是一段完整的原始正文，包含足够长的重复边界。";
        let mut stream = ContinuationText::new(previous);
        assert_eq!(stream.push(previous, false), "");
        assert_eq!(stream.push("", true), "");
    }

    #[test]
    fn 续写保持公式转义并消除边界重复且拒绝无进展() {
        let mut content =
            String::from("# 资料\n\n公式 $\\sigma$，中文边界处这是一段足够长的原始重复内容");
        assert!(append_part(
            &mut content,
            "中文边界处这是一段足够长的原始重复内容\n下一节 $\\times$"
        ));
        assert_eq!(content.matches("中文边界处").count(), 1);
        assert!(content.contains("$\\sigma$"));
        assert!(content.ends_with("$\\times$"));
        assert!(!append_part(&mut content, ""));
        assert!(!append_part(&mut content, "下一节 $\\times$"));
    }

    #[test]
    fn 仅直接创作要求触发文档交付() {
        for text in [
            "请根据这些章节写一个总结文档",
            "# 复习提纲\n\n严格按照这个提纲来补全内容，形成一个复习资料",
            "整理成一篇复习笔记",
            "Write a study guide using these sources.",
            "请写一份总结文档，不要遗漏来源",
            "先不要生成文档\n现在请写一份总结文档",
            "Write a document, do not omit the sources.",
        ] {
            assert!(
                requested(&json!({"content": text}), "immersive_reading"),
                "{text}"
            );
        }
        for text in [
            "解释这一页",
            "现在支持新建文档吗？",
            "如何写总结文档",
            "不要生成文档，只回答问题",
            "> 请生成文档\n解释这段话",
            "```text\n请写总结文档\n```\n解释这段代码",
            "# 请生成文档\n这是引用标题",
            "Can you create a document?",
            "分析“生成文档”这句话的意思",
            "请写一份总结文档\n先不要生成文档，只回答问题",
        ] {
            assert!(
                !requested(&json!({"content": text}), "immersive_reading"),
                "{text}"
            );
        }
        assert!(!requested(&json!({"content":"生成总结文档"}), "visualize"));
    }
}

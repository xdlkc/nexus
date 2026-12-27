use super::{Comparison, Design, Error, Layout, Part, Patch, check};

impl Comparison {
    /// Small offline vocabulary plus explicit form overrides. Never report
    /// a new revision if the instruction didn't change the actual preview.
    pub(super) fn edit(
        &self,
        current: &Design,
        part: Option<Part>,
        note: &str,
        patch: Patch,
    ) -> Result<Design, Error> {
        let mut next = current.clone();
        let a = &self.a.last().ok_or(Error::Missing)?.design;
        let b = &self.b.last().ok_or(Error::Missing)?.design;

        // Separate quoted copy before looking for layout instructions. For
        // example, changing the label to “向右” must not move the button.
        let (instructions, copy) = replacement(note, part);
        for clause in instructions.split(['，', ',', '。', '；', ';', '、']) {
            let compact = clause.replace(char::is_whitespace, "").to_ascii_uppercase();
            let has = |words: &[&str]| words.iter().any(|s| compact.contains(s));
            if has(&["不要", "不改", "不动", "别改", "别动", "不放"]) {
                continue;
            }
            let source = |words: &[&str]| {
                // Bind each noun to the nearest preceding version, so a
                // single sentence can borrow a layout and different copy.
                let pos = words.iter().filter_map(|s| compact.find(s)).min()?;
                let side = compact[..pos].rfind(['A', 'B'])?;
                Some(if compact.as_bytes()[side] == b'A' {
                    a
                } else {
                    b
                })
            };
            if let Some(view) = source(&["布局", "排版", "结构"]) {
                next.layout = view.layout;
            } else if has(&["页顶", "顶部", "顶端"]) {
                next.layout = Layout::Banner;
            } else if has(&["行内", "行中"]) {
                next.layout = Layout::Inline;
            }
            if let Some(view) = source(&["原因", "说明", "那句话", "文案"]) {
                next.reason.clone_from(&view.reason);
            }
            if let Some(view) = source(&["标题"]) {
                next.headline.clone_from(&view.headline);
            }
            if let Some(view) = source(&["按钮"]) {
                next.action.clone_from(&view.action);
                next.filled = view.filled;
                next.right = view.right;
            }
            if has(&["右边", "右侧", "靠右", "向右", "右对齐", "移到右", "放右"]) {
                next.right = true;
            } else if has(&["左边", "左侧", "靠左", "向左", "左对齐", "放左", "放下方"])
            {
                next.right = false;
            }
            if has(&["放大", "大一", "大点", "加大", "大字"]) {
                next.large = true;
            } else if has(&["缩小", "小一", "小点", "标准字号", "恢复字号"]) {
                next.large = false;
            }
            if has(&["实心", "高亮", "突出", "明显"]) {
                next.filled = true;
            } else if has(&["文字按钮", "文字链接", "改成链接"]) {
                next.filled = false;
            }
        }
        match copy {
            Some((Part::Action, text)) => next.action = text.into(),
            Some((Part::Reason, text)) => next.reason = text.into(),
            Some((Part::Headline, text)) => next.headline = text.into(),
            _ => {}
        }
        if let Some(layout) = patch.layout {
            next.layout = layout;
        }
        if let Some(value) = patch.headline {
            next.headline = value.trim().into();
        }
        if let Some(value) = patch.reason {
            next.reason = value.trim().into();
        }
        if let Some(value) = patch.action {
            next.action = value.trim().into();
        }
        if let Some(value) = patch.right {
            next.right = value;
        }
        if let Some(value) = patch.large {
            next.large = value;
        }
        if let Some(value) = patch.filled {
            next.filled = value;
        }
        check(&next.headline, 48)?;
        check(&next.action, 16)?;
        check(&next.reason, 96)?;
        if next == *current {
            return Err(Error::Invalid(
                "画面还没变。试试“重试靠右”，或展开“手动调整”直接改文字和位置。",
            ));
        }
        Ok(next)
    }
}

fn replacement(note: &str, part: Option<Part>) -> (String, Option<(Part, &str)>) {
    for verb in ["改成", "改为", "换成"] {
        let Some((prefix, rest)) = note.split_once(verb) else {
            continue;
        };
        let (before, object) = prefix
            .rsplit_once(['，', ',', '。', '；', ';', '、'])
            .unwrap_or(("", prefix));
        if object.contains("不要") || object.contains("别") {
            continue;
        }
        let target = if object.contains("按钮") || object == "重试" {
            Some(Part::Action)
        } else if object.contains("原因") || object.contains("文案") {
            Some(Part::Reason)
        } else if object.contains("标题") {
            Some(Part::Headline)
        } else {
            part
        };
        let Some(target) = target else {
            continue;
        };
        for (open, close) in [('「', '」'), ('“', '”'), ('"', '"')] {
            if let Some((copy, tail)) = rest
                .trim()
                .strip_prefix(open)
                .and_then(|s| s.split_once(close))
            {
                return (format!("{before}，{tail}"), Some((target, copy)));
            }
        }
        if object.ends_with("文字")
            || object.ends_with("标题")
            || object.ends_with("原因")
            || object.ends_with("文案")
        {
            return (before.into(), Some((target, rest.trim())));
        }
    }
    (note.into(), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::comparisons::Start;

    fn demo() -> Comparison {
        Comparison::start(
            Start {
                id: "demo-001".into(),
                brief: None,
            },
            "now".into(),
        )
        .unwrap()
    }

    #[test]
    fn cross_version_copy_and_alignment_are_independent() {
        let c = demo();
        let a = &c.a[0].design;
        let b = &c.b[0].design;
        for note in [
            "用 B 版布局，重试放右边，保留 A 版失败原因那句话",
            "重试放右边，保留 A 里失败原因那句话",
            "用B布局保留A文案且按钮靠右",
        ] {
            let next = c
                .edit(b, Some(Part::Action), note, Patch::default())
                .unwrap();
            assert_eq!(next.reason, a.reason);
            assert_eq!(next.layout, Layout::Inline);
            assert!(next.right);
            assert!(!b.right);
        }
    }

    #[test]
    fn quoted_text_and_explicit_settings_take_priority() {
        let c = demo();
        let next = c
            .edit(
                &c.a[0].design,
                Some(Part::Reason),
                "改成“请稍候，再试一次。”，按钮靠左",
                Patch {
                    right: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(next.reason, "请稍候，再试一次。");
        assert!(next.right);
    }

    #[test]
    fn literal_copy_does_not_execute_an_instruction_or_override_another_part() {
        let c = demo();
        let b = &c.b[0].design;
        let next = c
            .edit(
                b,
                Some(Part::Action),
                "改成「向右」，不要放大",
                Patch::default(),
            )
            .unwrap();
        assert_eq!(next.action, "向右");
        assert!(!next.right && !next.large);
        let next = c
            .edit(b, None, "按钮靠右，原因改为请稍后再试", Patch::default())
            .unwrap();
        assert_eq!(next.reason, "请稍后再试");
        assert!(next.right);
    }

    #[test]
    fn reject_empty_unknown_or_oversize_edits() {
        let c = demo();
        for note in ["", "感觉一般", "原因改成「」", "重试放右边"] {
            assert!(
                c.edit(&c.a[0].design, None, note, Patch::default())
                    .is_err()
            );
        }
        assert!(
            c.edit(
                &c.a[0].design,
                None,
                "",
                Patch {
                    action: Some("长".repeat(17)),
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
}

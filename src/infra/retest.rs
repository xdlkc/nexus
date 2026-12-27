//! A merge can prepare local copy, never a ticket input or outbound message.
use crate::adapters::github::parse_pr_thread_key;
use crate::core::engine::EngineState;
use crate::core::model::{ReportStatus, Ticket};
use crate::workers::lessons::ticket_repo;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Default, Serialize)]
pub struct Source {
    pub repo: String,
    pub number: String,
    pub ticket_id: String,
    pub title: String,
    pub summary: String,
    pub origin: String,
    pub at: String,
}

fn excerpt(text: &str, limit: usize) -> String {
    let mut chars = text.trim().chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

/// Keep the overview cheap: resolving report text is only necessary when a
/// merge arrives or the operator opens a repository's examples.
pub(crate) struct Merge<'a> {
    pub ticket: &'a Ticket,
    pub repo: &'a str,
    pub number: u64,
    key: &'a str,
    at: &'a str,
}

impl Merge<'_> {
    pub(crate) fn source(self) -> Source {
        let ticket = self.ticket;
        let repo = self.repo.to_ascii_lowercase();
        let number = self.number;
        let url = format!("https://github.com/{repo}/pull/{number}");
        // Avoid attaching a later round's report for a different PR.
        let only_pr = ticket.follows.iter().filter(|f| f.own).count() == 1;
        let report = ticket.assignments.iter().rev().find_map(|assignment| {
            let report = assignment.latest_report.as_ref()?;
            (report.status == ReportStatus::Ready
                && !report.summary.trim().is_empty()
                && match report.pull_request_url.as_deref() {
                    Some(link) => link.trim_end_matches('/').eq_ignore_ascii_case(&url),
                    None => only_pr && report.at.as_str() <= self.at,
                })
            .then_some(report)
        });
        let origin = match ticket.github_issue() {
            Some((_, issue)) if issue > 0 => format!("https://github.com/{repo}/issues/{issue}"),
            _ => format!("工单 {}", ticket.id),
        };
        Source {
            repo,
            number: number.to_string(),
            ticket_id: ticket.id.clone(),
            title: excerpt(&ticket.title, 100),
            summary: report.map_or_else(
                || "未找到对应的交付汇报，请对照 PR 核实。".into(),
                |report| excerpt(&report.summary, 280),
            ),
            origin,
            at: self.at.to_owned(),
        }
    }
}

/// Only a bound repository and an unambiguous own follow can supply a link.
/// Never pick an origin by ticket ID when two tickets claim the same PR.
pub(crate) fn merged(state: &EngineState) -> Vec<Merge<'_>> {
    let mut claims = BTreeMap::new();
    for ticket in state.tickets.values().filter(|t| !t.follows.is_empty()) {
        let Some(repo) = ticket_repo(ticket) else {
            continue;
        };
        for follow in ticket.follows.iter().filter(|f| f.own) {
            let Some(closed) = follow.closed.as_ref().filter(|c| c.outcome == "merged") else {
                continue;
            };
            let Some((name, number)) = parse_pr_thread_key(&follow.thread_key) else {
                continue;
            };
            if number == 0 || !repo.eq_ignore_ascii_case(&name) {
                continue;
            }
            claims
                .entry((repo.to_ascii_lowercase(), number))
                .and_modify(|claim| *claim = None)
                .or_insert(Some(Merge {
                    ticket,
                    repo,
                    number,
                    key: &follow.thread_key,
                    at: &closed.at,
                }));
        }
    }
    let mut merges: Vec<_> = claims.into_values().flatten().collect();
    merges.sort_by_key(|pr| (pr.at, pr.number));
    merges
}

/// Compare committed and staged follows, not timestamps. Repeated polls, even
/// after opting in or resuming a paused format, must not backfill an old merge.
pub(crate) fn new_merges(before: &EngineState, after: &EngineState) -> Vec<Source> {
    merged(after)
        .into_iter()
        .filter(|pr| {
            before.tickets.get(&pr.ticket.id).is_some_and(|old| {
                old.is_open()
                    && old
                        .follows
                        .iter()
                        .any(|f| f.own && f.thread_key == pr.key && f.closed.is_none())
            })
        })
        .map(Merge::source)
        .collect()
}

/// One pass through the format. Report text containing braces stays literal.
pub fn render(format: &str, source: &Source) -> Option<String> {
    if format.contains('\0') || format.chars().count() > 1200 {
        return None;
    }
    let mut rest = format;
    let mut text = String::new();
    let mut fields = 0;
    while let Some((literal, tag)) = rest.split_once("{{") {
        fields += 1;
        if fields > 12 || literal.contains("}}") {
            return None;
        }
        text.push_str(literal);
        let (name, suffix) = tag.split_once("}}")?;
        match name {
            "任务" => text.push_str(&source.title),
            "汇报" => text.push_str(&source.summary),
            "来源" => text.push_str(&source.origin),
            "PR" => text.push_str(&format!(
                "https://github.com/{}/pull/{}",
                source.repo, source.number
            )),
            _ => return None,
        }
        rest = suffix;
    }
    text.push_str(rest);
    (fields > 0 && !rest.contains("}}")).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_literal_and_preview_is_bounded() {
        let sample = Source {
            repo: "demo/export".into(),
            number: "41".into(),
            title: "下载".into(),
            summary: "文本 {{来源}}".into(),
            origin: "工单 7".into(),
            ..Source::default()
        };
        assert_eq!(
            render("{{任务}}｜{{汇报}}\n{{PR}} {{来源}}", &sample).unwrap(),
            "下载｜文本 {{来源}}\nhttps://github.com/demo/export/pull/41 工单 7"
        );
        for bad in [
            "",
            "plain",
            "{{}}",
            "{{PR",
            "{{PR}}}}",
            "}}{{PR}}",
            "{{来源}}{{私聊}}",
            "\0{{任务}}",
        ] {
            assert!(render(bad, &sample).is_none(), "{bad}");
        }
        assert!(render(&"{{PR}}".repeat(13), &sample).is_none());
        assert!(render(&"{{PR}}".repeat(12), &sample).is_some());
        assert!(render(&format!("{}{{{{PR}}}}", "🎉".repeat(1194)), &sample).is_some());
        assert!(render(&format!("{}{{{{PR}}}}", "🎉".repeat(1195)), &sample).is_none());
        assert_eq!(excerpt("   发🎉布   ", 2), "发🎉…");
    }
}

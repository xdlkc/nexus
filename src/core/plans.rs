//! One original request, independently tracked items. Only dispatch touches the engine.
use super::{engine::Engine, model::ExecutionTarget};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const SAMPLE_SOURCE: &str =
    "修好导出重试时的重复下载，准备一分钟的演示讲稿，整理上周的试用反馈。";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Create {
    pub id: String,
    pub title: String,
    pub source: String,
    pub items: Vec<Draft>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    pub brief: String,
    pub revisit_on: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub brief: String,
    pub revisit_on: Option<String>,
    pub note: String,
    pub done: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Item {
    pub current: Entry,
    pub history: Vec<Entry>,
    pub ticket_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Plan {
    pub id: String,
    pub title: String,
    pub source: String,
    pub items: Vec<Item>,
    pub revision: u32,
    #[serde(default)]
    pub created_at: Option<String>,
    pub updated_at: String,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    pub index: usize,
    pub brief: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Edit {
        revision: u32,
        index: usize,
        entry: Entry,
    },
    Rename {
        revision: u32,
        title: String,
    },
    SetArchived {
        revision: u32,
        archived: bool,
    },
    Dispatch {
        revision: u32,
        repo: String,
        preset_id: String,
        target: ExecutionTarget,
        items: Vec<Selection>,
    },
}

impl Change {
    pub fn revision(&self) -> u32 {
        match self {
            Self::Edit { revision, .. }
            | Self::Rename { revision, .. }
            | Self::SetArchived { revision, .. }
            | Self::Dispatch { revision, .. } => *revision,
        }
    }
}

fn valid_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= limit && !value.contains('\0')
}

// Calendar days belong to the operator. Never shift through a UTC timestamp.
fn valid_item(brief: &str, day: Option<&str>) -> bool {
    valid_text(brief, 1000)
        && brief == brief.trim()
        && day.is_none_or(|s| {
            s.len() == 10
                && !s.starts_with("0000")
                && s.parse::<chrono::NaiveDate>()
                    .is_ok_and(|d| d.to_string() == s)
        })
}

impl Plan {
    pub fn create(request: Create, now: &str) -> Option<Self> {
        let Create {
            id,
            title,
            source,
            items,
        } = request;
        if id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || !valid_text(&source, 4000)
            || !valid_text(&title, 80)
            || !(2..=8).contains(&items.len())
            || !items
                .iter()
                .all(|d| valid_item(&d.brief, d.revisit_on.as_deref()))
        {
            return None;
        }
        let items = items
            .into_iter()
            .map(|d| Item {
                current: Entry {
                    brief: d.brief,
                    revisit_on: d.revisit_on,
                    note: String::new(),
                    done: false,
                },
                history: Vec::new(),
                ticket_id: None,
            })
            .collect();
        Some(Self {
            id,
            title: title.trim().to_owned(),
            source,
            items,
            revision: 1,
            created_at: Some(now.into()),
            updated_at: now.into(),
            archived: false,
        })
    }

    pub fn rename(&mut self, title: &str) -> Result<(), &'static str> {
        let title = title.trim();
        if !valid_text(title, 80) {
            return Err("名称请填写 1 到 80 字");
        }
        if self.title == title {
            return Err("名称没有变化");
        }
        self.title = title.to_owned();
        Ok(())
    }

    pub fn set_archived(&mut self, archived: bool) -> Result<(), &'static str> {
        if self.archived == archived {
            return Err("归档状态没有变化");
        }
        self.archived = archived;
        Ok(())
    }

    pub fn open_items(&self) -> impl Iterator<Item = &Entry> {
        self.items
            .iter()
            .map(|item| &item.current)
            .filter(|entry| !entry.done)
    }

    pub fn edit(&mut self, index: usize, entry: Entry) -> Result<(), &'static str> {
        let Some(item) = self.items.get_mut(index) else {
            return Err("请选择已有事项");
        };
        if !valid_item(&entry.brief, entry.revisit_on.as_deref())
            || entry.note.chars().count() > 2000
            || entry.note.contains('\0')
        {
            return Err("请核对日期，事项限 1 到 1000 字，进展限 2000 字");
        }
        if item.ticket_id.is_some() && item.current.brief != entry.brief {
            return Err("已派发的原需求不能改写，请在对应工单上补充");
        }
        if item.current == entry {
            return Err("事项没有变化");
        }
        item.history
            .insert(0, std::mem::replace(&mut item.current, entry));
        item.history.truncate(5);
        Ok(())
    }

    /// Stage on an unpublished engine. Positions are stable once the plan is confirmed.
    pub fn dispatch(
        &mut self,
        staged: &mut Engine,
        repo: String,
        target: ExecutionTarget,
        items: &[Selection],
        now: &str,
    ) -> Result<(), &'static str> {
        if self.archived {
            return Err("请先恢复托付再派发事项");
        }
        let mut seen = BTreeSet::new();
        if items.is_empty()
            || !items.iter().all(|s| {
                seen.insert(s.index)
                    && self.items.get(s.index).is_some_and(|item| {
                        item.ticket_id.is_none()
                            && !item.current.done
                            && item.current.brief == s.brief
                    })
            })
        {
            return Err("请选择未完成且未派发的事项，核对每一条原文");
        }
        for selected in items {
            let id = staged
                .accept_web_ticket(
                    repo.clone(),
                    &selected.brief,
                    format!("plan:{}:{}", self.id, selected.index),
                    target.clone(),
                    BTreeSet::new(),
                    now,
                )
                .map_err(|_| "无法创建独立工单，请刷新托付后核对")?;
            staged
                .state
                .tickets
                .get_mut(&id)
                .expect("just accepted")
                .plan_id = Some(self.id.clone());
            self.items[selected.index].ticket_id = Some(id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_days_and_unicode_are_bounded_without_shifting_or_truncating() {
        assert!(valid_item(&"🍊".repeat(1000), Some("2028-02-29")));
        assert!(!valid_item(&"🍊".repeat(1001), None));
        for date in [
            "2027-02-29",
            "2026-1-10",
            "2027-01-02T00:00:00Z",
            "0000-01-01",
        ] {
            assert!(!valid_item("工作", Some(date)));
        }
        assert!(!valid_item("  ", None));
    }

    #[test]
    fn only_keep_five_prior_entries_and_only_count_open_dates() {
        let mut plan = Plan::create(serde_json::from_value(serde_json::json!({
            "id": "a".repeat(32), "title": "交接", "source": "写稿；演示",
            "items": [{"brief":"写稿","revisit_on":"2026-12-27"}, {"brief":"演示","revisit_on":"2027-01-04"}]
        })).unwrap(), "now").unwrap();
        for i in 1..=7 {
            plan.edit(
                0,
                Entry {
                    brief: format!("第{i}版"),
                    revisit_on: None,
                    note: String::new(),
                    done: i == 7,
                },
            )
            .unwrap();
        }
        assert_eq!(plan.items[0].history.len(), 5);
        assert_eq!(plan.items[0].history[4].brief, "第2版");
        assert!(plan.items[1].history.is_empty());
        assert_eq!(plan.open_items().next().unwrap().brief, "演示");
    }
}

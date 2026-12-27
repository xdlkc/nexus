//! Two local, executable variations of the same list. Neither generating
//! a candidate nor choosing one has access to the engine or a git remote.
mod edit;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const TEMPLATE: &str = include_str!("preview.html");

pub(crate) fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, PartialEq)]
pub(crate) enum Error {
    Invalid(&'static str),
    Missing,
    Conflict,
    Storage,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Start {
    pub id: String,
    /// No brief means the one-click rehearsal, using the exact same renderer.
    pub brief: Option<Brief>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Brief {
    prompt: String,
    #[serde(default)]
    page: String,
    #[serde(default)]
    item: String,
    #[serde(default)]
    headline: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    reason_a: String,
    #[serde(default)]
    reason_b: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) enum Side {
    A,
    B,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Viewport {
    Desktop,
    Mobile,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Part {
    Page,
    Item,
    Headline,
    Reason,
    Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Layout {
    Banner,
    Inline,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
struct Design {
    layout: Layout,
    headline: String,
    reason: String,
    action: String,
    right: bool,
    large: bool,
    filled: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Patch {
    layout: Option<Layout>,
    headline: Option<String>,
    reason: Option<String>,
    action: Option<String>,
    right: Option<bool>,
    large: Option<bool>,
    filled: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Update {
    pub revision: u32,
    pub change: Change,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub(crate) enum Change {
    Revise {
        side: Side,
        version: usize,
        viewport: Viewport,
        part: Option<Part>,
        note: String,
        #[serde(default)]
        patch: Patch,
    },
    Choose {
        side: Side,
        version: usize,
        viewport: Viewport,
    },
    Discard,
}

#[derive(Serialize, Deserialize)]
struct Feedback {
    viewport: Viewport,
    part: Option<Part>,
    note: String,
    // Pin references to the source as it was when the user compared the two.
    other_version: usize,
}

#[derive(Serialize, Deserialize)]
struct Version {
    design: Design,
    feedback: Option<Feedback>,
}

#[derive(Serialize, Deserialize)]
struct Sample {
    page: String,
    records: [String; 3],
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Open,
    Chosen {
        side: Side,
        version: usize,
        viewport: Viewport,
        draft: String,
    },
    Discarded,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Comparison {
    pub id: String,
    pub revision: u32,
    pub template: String,
    demo: bool,
    prompt: String,
    sample: Sample,
    last_edited: Option<Side>,
    a: Vec<Version>,
    b: Vec<Version>,
    outcome: Outcome,
    updated_at: String,
}

fn check(value: &str, max: usize) -> Result<(), Error> {
    if value.trim().is_empty() || value.chars().count() > max || value.chars().any(char::is_control)
    {
        return Err(Error::Invalid("请检查文字长度，去掉空行和控制字符"));
    }
    Ok(())
}

fn field(value: &str, fallback: &str, limit: usize) -> Result<String, Error> {
    let value = if value.trim().is_empty() {
        fallback
    } else {
        value.trim()
    };
    check(value, limit)?;
    Ok(value.into())
}

impl Comparison {
    pub fn start(start: Start, now: String) -> Result<Self, Error> {
        if !(8..=64).contains(&start.id.len())
            || !start
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(Error::Invalid("对照编号无效"));
        }
        let demo = start.brief.is_none();
        let brief = start.brief.unwrap_or_else(|| Brief {
            prompt: "导出失败提示做两种，手机上也看得清".into(),
            ..Default::default()
        });
        let prompt = brief.prompt.trim();
        check(prompt, 240)?;
        let kind = [
            "导出", "导入", "上传", "下载", "同步", "备份", "发布", "邀请", "支付", "提交", "保存",
        ]
        .into_iter()
        .find(|name| prompt.contains(name))
        .unwrap_or("任务");
        let records = match kind {
            "支付" => ["年度会员", "团队套餐", "存储空间"],
            "邀请" => ["产品组", "设计组", "工程组"],
            "上传" | "发布" | "提交" | "保存" => {
                ["产品手册.pdf", "封面设计.png", "交付清单.xlsx"]
            }
            "同步" | "备份" => ["共享文件夹", "项目资料", "个人空间"],
            _ => ["销售明细.xlsx", "订单汇总.csv", "客户清单.xlsx"],
        };
        let sample = Sample {
            page: field(&brief.page, &format!("{kind}记录"), 32)?,
            records: [
                field(&brief.item, records[0], 72)?,
                records[1].into(),
                records[2].into(),
            ],
        };
        let headline = field(&brief.headline, &format!("{kind}失败"), 48)?;
        let action = field(&brief.action, "重试", 16)?;
        let large = prompt.contains("大字") || prompt.contains("放大");
        let initial = |layout, reason| {
            vec![Version {
                design: Design {
                    layout,
                    reason,
                    headline: headline.clone(),
                    action: action.clone(),
                    right: layout == Layout::Banner,
                    filled: layout == Layout::Banner,
                    large,
                },
                feedback: None,
            }]
        };
        Ok(Self {
            id: start.id,
            demo,
            prompt: prompt.into(),
            sample,
            template: digest(TEMPLATE.as_bytes()),
            revision: 1,
            last_edited: None,
            a: initial(
                Layout::Banner,
                field(&brief.reason_a, "网络连接超时，请稍后重试。", 96)?,
            ),
            b: initial(Layout::Inline, field(&brief.reason_b, "连接超时", 96)?),
            outcome: Outcome::Open,
            updated_at: now,
        })
    }

    fn versions(&self, side: Side) -> &[Version] {
        match side {
            Side::A => &self.a,
            Side::B => &self.b,
        }
    }

    fn current(&self, side: Side, version: usize) -> Result<&Version, Error> {
        let versions = self.versions(side);
        if versions.len() != version {
            return Err(Error::Conflict);
        }
        versions.last().ok_or(Error::Missing)
    }

    pub fn apply(&mut self, update: Update, now: String) -> Result<(), Error> {
        if self.revision != update.revision || !matches!(self.outcome, Outcome::Open) {
            return Err(Error::Conflict);
        }
        match update.change {
            Change::Discard => self.outcome = Outcome::Discarded,
            Change::Choose {
                side,
                version,
                viewport,
            } => {
                let draft = self.draft(side, version)?;
                self.outcome = Outcome::Chosen {
                    side,
                    version,
                    viewport,
                    draft,
                };
            }
            Change::Revise {
                side,
                version,
                viewport,
                part,
                note,
                patch,
            } => {
                let current = self.current(side, version)?;
                let note = note.trim();
                if !note.is_empty() {
                    check(note, 400)?;
                }
                let design = self.edit(&current.design, part, note, patch)?;
                self.last_edited = Some(side);
                let (target, other) = match side {
                    Side::A => (&mut self.a, &self.b),
                    Side::B => (&mut self.b, &self.a),
                };
                target.push(Version {
                    design,
                    feedback: Some(Feedback {
                        viewport,
                        part,
                        note: note.into(),
                        other_version: other.len(),
                    }),
                });
            }
        }
        self.updated_at = now;
        self.revision += 1;
        Ok(())
    }

    fn draft(&self, side: Side, version: usize) -> Result<String, Error> {
        let view = &self.current(side, version)?.design;
        let layout = match view.layout {
            Layout::Banner => "页顶提醒，标明对应记录",
            Layout::Inline => "行内提醒，放在对应记录下方",
        };
        let position = if view.right { "右侧" } else { "下方靠左" };
        let size = if view.large { "放大" } else { "标准" };
        let style = if view.filled {
            "实心按钮"
        } else {
            "文字按钮"
        };
        let label = if self.demo {
            "演练草稿"
        } else {
            "交付草稿"
        };
        Ok(format!(
            "{label} · {} · {side:?} 版第 {version} 稿\n\
             原需求｜{}\n\
             采用方案｜{layout}。提示用{size}字号，在{position}显示{style}「{}」。\n\
             标题｜{}\n原因｜{}\n\
             验收步骤\n\
             1. 在桌面和手机宽度下打开「{}」，用「{}」复现提示，核对文字和操作位置。\n\
             2. 点击「{}」，处理中禁止重复操作，完成后更新原记录，其余两条保持不变。\n\
             3. 检查窄屏换行、键盘操作和触控区域。\n\
             本地对照 {} · 模板 {}",
            self.sample.page,
            self.prompt,
            view.action,
            view.headline,
            view.reason,
            self.sample.page,
            self.sample.records[0],
            view.action,
            self.id,
            &self.template[..8]
        ))
    }

    /// Only the selected scene and design are embedded, never feedback or a sibling.
    pub fn render(&self, template: &str, side: Side, version: usize) -> Result<String, Error> {
        let design = &self
            .versions(side)
            .get(version.checked_sub(1).ok_or(Error::Missing)?)
            .ok_or(Error::Missing)?
            .design;
        let data = serde_json::json!({ "sample": self.sample, "design": design });
        let escaped = data.to_string().replace('<', "\\u003c");
        Ok(template.replacen("/*NEXUS_DATA*/", &escaped, 1))
    }
}

//! Each report has its own recipient, copy and outcome, even on a shared ticket.
//! An operator's release check and the reporter's answer are independent facts.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Report {
    pub origin: String,
    pub quote: String,
    pub ticket_id: Option<String>,
    pub origin_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Feedback {
    pub id: String,
    pub report: Report,
    pub revision: u32,
    pub created_at: String,
    pub updated_at: String,
    pub rounds: Vec<Round>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub(crate) struct Delivery {
    pub revision: Option<String>,
    pub label: String,
    pub can_verify: bool,
    pub can_return: bool,
    pub prs: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Note {
    text: String,
    at: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Round {
    version: String,
    evidence: String,
    steps: String,
    verified_at: String,
    delivery: Option<Delivery>,
    draft: String,
    contacted_at: Option<String>,
    resolved: Option<Note>,
    recurrence: Option<Note>,
    returned: Option<Note>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Reported,
    Verified,
    Contacted,
    Resolved,
    Reopened,
    Returned,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Edit {
        report: Report,
    },
    Verify {
        version: String,
        evidence: String,
        steps: String,
        brief: Option<String>,
    },
    Save {
        body: String,
    },
    Contact {
        body: String,
    },
    Resolve {
        reply: String,
    },
    Reopen {
        reply: String,
    },
    Return {
        brief: String,
        body: String,
    },
}

fn checked(value: String, limit: usize) -> Result<String, &'static str> {
    let value = value.trim();
    if value.is_empty() || value.contains('\0') || value.chars().count() > limit {
        return Err("请填写完整内容，并检查字数");
    }
    Ok(value.to_owned())
}

impl Report {
    fn validate(self) -> Result<Self, &'static str> {
        Ok(Self {
            origin: checked(self.origin, 80)?,
            quote: checked(self.quote, 2000)?,
            ticket_id: self.ticket_id,
            origin_id: self.origin_id,
        })
    }
}

impl Feedback {
    pub fn new(id: String, report: Report, now: &str) -> Result<Self, &'static str> {
        Ok(Self {
            id,
            report: report.validate()?,
            revision: 1,
            created_at: now.into(),
            updated_at: now.into(),
            rounds: vec![],
        })
    }

    pub fn stage(&self) -> Stage {
        use Stage::*;
        match self.rounds.last() {
            None => Reported,
            Some(r) if r.returned.is_some() => Returned,
            Some(r) if r.recurrence.is_some() => Reopened,
            Some(r) if r.resolved.is_some() => Resolved,
            Some(r) if r.contacted_at.is_some() => Contacted,
            Some(_) => Verified,
        }
    }

    pub fn apply(
        &mut self,
        action: Action,
        delivery: Option<&Delivery>,
        now: &str,
    ) -> Result<(), &'static str> {
        use Stage::*;
        let stage = self.stage();
        let current = self.rounds.last_mut();
        let note = |text| -> Result<Note, &'static str> {
            Ok(Note {
                text: checked(text, 2000)?,
                at: now.into(),
            })
        };
        match action {
            Action::Edit { report } if stage == Reported => self.report = report.validate()?,
            Action::Verify {
                version,
                evidence,
                steps,
                brief,
            } if matches!(stage, Reported | Verified | Reopened | Returned) => {
                if delivery.is_some_and(|d| !d.can_verify)
                    || delivery.and_then(|d| d.revision.as_ref()) != brief.as_ref()
                {
                    return Err("工单尚未交付或交付已变化，请刷新后核对");
                }
                let version = checked(version, 80)?;
                let evidence = checked(evidence, 1000)?;
                let steps = checked(steps, 600)?;
                // Only explicitly shareable fields enter outgoing copy.
                let draft = format!(
                    "我在 {version} 试过了，能帮忙再看看吗？\n\n{steps}\n\n如果还有问题，请回复版本和实际结果。"
                );
                let round = Round {
                    version,
                    evidence,
                    steps,
                    draft,
                    verified_at: now.into(),
                    delivery: delivery.cloned(),
                    contacted_at: None,
                    resolved: None,
                    recurrence: None,
                    returned: None,
                };
                // A correction may replace an unsent draft, never an earlier contact.
                if let Some(previous) = current.filter(|_| stage == Verified) {
                    *previous = round;
                } else {
                    self.rounds.push(round);
                }
            }
            Action::Save { body } if stage == Verified => {
                current.unwrap().draft = checked(body, 2000)?;
            }
            Action::Contact { body } if stage == Verified => {
                let round = current.unwrap();
                if round.delivery.as_ref() != delivery {
                    return Err("工单已变化，请重新核对可用版本");
                }
                round.draft = checked(body, 2000)?;
                round.contacted_at = Some(now.into());
            }
            Action::Resolve { reply } if stage == Contacted => {
                current.unwrap().resolved = Some(note(reply)?);
            }
            Action::Reopen { reply } if matches!(stage, Contacted | Resolved) => {
                current.unwrap().recurrence = Some(note(reply)?);
            }
            Action::Return { brief, body } if stage == Reopened => {
                if !delivery.is_some_and(|d| d.can_return && d.revision.as_ref() == Some(&brief)) {
                    return Err("当前工单已变化或无法续办");
                }
                current.unwrap().returned = Some(note(body)?);
            }
            _ => return Err("当前步骤不能执行此操作，请先核对回访进度"),
        }
        self.revision += 1;
        self.updated_at = now.into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            origin: "群 A".into(),
            quote: "原话".into(),
            ticket_id: None,
            origin_id: None,
        }
    }

    fn verify(version: &str) -> Action {
        Action::Verify {
            version: version.into(),
            evidence: "已实测".into(),
            steps: "再试一次".into(),
            brief: None,
        }
    }

    #[test]
    fn invalid_input_cannot_advance_a_round() {
        let mut item = Feedback::new("one".into(), report(), "now").unwrap();
        for value in [" ".into(), "\0".into(), "测".repeat(81)] {
            assert!(item.apply(verify(&value), None, "later").is_err());
        }
        assert_eq!(item.stage(), Stage::Reported);
        assert_eq!(item.revision, 1);
        assert_eq!(item.updated_at, "now");
        item.apply(verify(&"测".repeat(80)), None, "later").unwrap();
        assert_eq!(item.stage(), Stage::Verified);
    }

    #[test]
    fn only_unsent_checks_can_be_replaced() {
        let mut item = Feedback::new("one".into(), report(), "now").unwrap();
        item.apply(verify("v1"), None, "now").unwrap();
        item.apply(verify("v2"), None, "now").unwrap();
        assert_eq!(item.rounds.len(), 1);
        assert!(item.rounds[0].draft.contains("v2"));
        item.apply(
            Action::Contact {
                body: "实际文案".into(),
            },
            None,
            "now",
        )
        .unwrap();
        assert!(item.apply(verify("v3"), None, "now").is_err());
        assert!(
            item.apply(Action::Edit { report: report() }, None, "now")
                .is_err()
        );
        assert_eq!(item.rounds[0].draft, "实际文案");
    }
}

//! A signup sheet is one consistency boundary, separate from tickets and worker state.
mod rules;

pub use rules::{Device, Rules, now};
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("报名页没有开放，请向组织者确认链接")]
    Missing,
    #[error("无法确认你的报名身份，请在原来的浏览器打开")]
    Identity,
    #[error("暂时无法保存或读取报名，请重试")]
    Storage(#[from] anyhow::Error),
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.into())
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Storage(error.into())
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub device: Device,
    pub slot: String,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Status {
    Confirmed,
    Waiting,
    Reserved,
    Expired,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
struct Person {
    id: u64,
    name: String,
    choice: Choice,
    status: Status,
}

#[derive(Serialize, Deserialize)]
struct Registration {
    // A digest of the per-sheet browser key. Never returned in either projection.
    owner: String,
    person: Person,
}

#[derive(Serialize, Deserialize)]
pub struct Sheet {
    prompt: String,
    demo: bool,
    pub published: bool,
    rules: Rules,
    revision: u64,
    // Registrations since this revision only consumed capacity. Other actions
    // invalidate older join requests, including replays after cancellation.
    join_floor: u64,
    entries: Vec<Registration>,
    openings: Vec<Choice>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Manage {
    Edit { text: String },
    Set { rules: Rules },
    Publish,
    Promote { id: u64 },
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Respond {
    Join {
        choice: Choice,
        name: String,
        wait: bool,
    },
    Cancel {
        id: u64,
    },
}

#[derive(Serialize)]
struct Remaining {
    device: Device,
    remaining: usize,
}

#[derive(Serialize)]
struct Slot {
    start: String,
    remaining: usize,
}

// Explicit allow list. In particular no prompt, other people, management IDs,
// invitations or even the contents of the organizer's rule editor.
#[derive(Serialize)]
pub struct Participant {
    title: String,
    demo: bool,
    revision: u64,
    groups: Vec<Remaining>,
    slots: Vec<Slot>,
    mine: Option<Person>,
}

#[derive(Serialize)]
struct Invitation {
    id: Option<u64>,
    message: String,
}

#[derive(Serialize)]
pub struct Organizer {
    id: i64,
    share: Option<String>,
    prompt: String,
    rules: Rules,
    preview: Participant,
    people: Vec<Person>,
    invitations: Vec<Invitation>,
}

impl Participant {
    fn available(&self, choice: &Choice) -> Result<bool> {
        let group = self
            .groups
            .iter()
            .find(|g| g.device == choice.device)
            .ok_or(Error::Conflict("设备组有变，请重新选择"))?;
        let slot = self
            .slots
            .iter()
            .find(|s| s.start == choice.slot)
            .ok_or(Error::Conflict("这个时段已关闭，请重新选择"))?;
        Ok(group.remaining > 0 && slot.remaining > 0)
    }

    fn reserve(&mut self, choice: &Choice) {
        for g in &mut self.groups {
            if g.device == choice.device {
                g.remaining -= 1;
            }
        }
        for slot in &mut self.slots {
            if slot.start == choice.slot {
                slot.remaining -= 1;
            }
        }
    }
}

impl Sheet {
    pub fn new(prompt: &str, demo: bool) -> Result<Self> {
        let prompt = if demo { rules::EXAMPLE } else { prompt.trim() };
        if prompt.is_empty() || prompt.chars().count() > 500 {
            return Err(Error::Invalid("用 1 到 500 个字说说想约谁、做什么"));
        }
        let rules = Rules::generate(prompt, now().date())?;
        let mut sheet = Self {
            prompt: prompt.into(),
            demo,
            published: demo,
            rules,
            revision: 1,
            join_floor: 1,
            entries: vec![],
            openings: vec![],
        };
        if demo {
            let slots = sheet.rules.slots();
            for (name, device, index) in [
                ("顾言", Device::Android, 0),
                ("林夏", Device::Ios, 0),
                ("陈一", Device::Android, 2),
                ("周晓", Device::Ios, 3),
                ("苏禾", Device::Ios, 5),
            ] {
                sheet.add(
                    "sample",
                    name.into(),
                    Choice {
                        device,
                        slot: slots[index].clone(),
                    },
                    Status::Confirmed,
                );
            }
        }
        Ok(sheet)
    }

    fn add(&mut self, owner: &str, name: String, choice: Choice, status: Status) {
        self.revision += 1;
        self.entries.push(Registration {
            owner: owner.into(),
            person: Person {
                id: self.revision,
                name,
                choice,
                status,
            },
        });
    }

    pub fn check(&self, revision: u64, joining: bool) -> Result<()> {
        let floor = if joining {
            self.join_floor
        } else {
            self.revision
        };
        if !(floor..=self.revision).contains(&revision) {
            return Err(Error::Conflict("报名有变化，请核对最新名额后重试"));
        }
        Ok(())
    }

    fn empty(&self) -> Participant {
        Participant {
            title: self.rules.title.clone(),
            demo: self.demo,
            revision: self.revision,
            groups: self
                .rules
                .groups
                .iter()
                .map(|g| Remaining {
                    device: g.device,
                    remaining: g.quota,
                })
                .collect(),
            slots: self
                .rules
                .slots()
                .into_iter()
                .map(|start| Slot {
                    start,
                    remaining: self.rules.per_slot,
                })
                .collect(),
            mine: None,
        }
    }

    pub fn participant(&self, owner: Option<&str>) -> Participant {
        let mut view = self.empty();
        for entry in &self.entries {
            let person = &entry.person;
            if owner == Some(&entry.owner) {
                view.mine = Some(person.clone());
            }
            if matches!(person.status, Status::Confirmed | Status::Reserved) {
                view.reserve(&person.choice);
            }
        }
        let current = now().format("%Y-%m-%d %H:%M").to_string();
        view.slots.retain(|s| s.start > current);
        view
    }

    // A hold is only valid until the session starts. Recompute the next
    // eligible offer on reads too, even if nobody has written since then.
    pub fn expire(&mut self, current: &str) -> Result<()> {
        let mut changed = false;
        for entry in &mut self.entries {
            let p = &mut entry.person;
            if matches!(p.status, Status::Waiting | Status::Reserved)
                && p.choice.slot.as_str() <= current
            {
                p.status = Status::Expired;
                changed = true;
            }
        }
        if changed {
            self.reconcile()?;
        }
        Ok(())
    }

    // Rebuild holds FIFO on both dimensions after every change. While a draft
    // awaits confirmation a late arrival cannot take the same place.
    fn reconcile(&mut self) -> Result<()> {
        let mut view = self.empty();
        for entry in &self.entries {
            let p = &entry.person;
            if p.status == Status::Expired {
                continue;
            }
            let available = view.available(&p.choice).map_err(|_| {
                Error::Conflict(
                    "要移除的时段或设备已经有人报名或候补。请先和同事确认取消，再调整规则",
                )
            })?;
            if p.status == Status::Confirmed {
                if !available {
                    return Err(Error::Conflict(
                        "已有报名超出新名额，请调高人数或每个时段的上限",
                    ));
                }
                view.reserve(&p.choice);
            }
        }
        for entry in &mut self.entries {
            let p = &mut entry.person;
            if matches!(p.status, Status::Waiting | Status::Reserved) {
                p.status = if view.available(&p.choice)? {
                    view.reserve(&p.choice);
                    Status::Reserved
                } else {
                    Status::Waiting
                };
            }
        }
        self.openings.retain(|c| view.available(c).unwrap_or(false));
        Ok(())
    }

    pub fn manage(&mut self, action: Manage) -> Result<()> {
        match action {
            Manage::Edit { text } => {
                if text.chars().count() > 200 {
                    return Err(Error::Invalid("每次修改请控制在 200 字内"));
                }
                self.rules.revise(&text)?;
                self.rules.validate(now().date(), Some(self.rules.start))?;
            }
            Manage::Set { rules } => {
                rules.validate(now().date(), Some(self.rules.start))?;
                self.rules = rules;
            }
            Manage::Publish => self.published = true,
            Manage::Promote { id } => {
                let current = now().format("%Y-%m-%d %H:%M").to_string();
                let entry = self
                    .entries
                    .iter_mut()
                    .find(|e| {
                        e.person.id == id
                            && e.person.status == Status::Reserved
                            && e.person.choice.slot > current
                    })
                    .ok_or(Error::Conflict("这个候补邀请已失效，请查看最新安排"))?;
                entry.person.status = Status::Confirmed;
            }
        }
        self.revision += 1;
        self.join_floor = self.revision;
        self.reconcile()
    }

    pub fn respond(&mut self, owner: &str, action: Respond) -> Result<()> {
        let mine = self.entries.iter().position(|e| e.owner == owner);
        match action {
            Respond::Join { name, choice, wait } => {
                if mine.is_some() {
                    return Err(Error::Conflict("你已经报过名了，换时段请先取消"));
                }
                let name = name.trim();
                if name.is_empty() || name.chars().count() > 30 || name.contains(char::is_control) {
                    return Err(Error::Invalid("请填写 1 到 30 字的称呼"));
                }
                if self.participant(None).available(&choice)? == wait {
                    return Err(Error::Conflict("名额有变化，请确认要报名还是候补"));
                }
                if wait && self.entries.len() >= 500 {
                    return Err(Error::Invalid("候补人数已达上限，请联系组织者"));
                }
                let status = if wait {
                    Status::Waiting
                } else {
                    Status::Confirmed
                };
                self.add(owner, name.into(), choice.clone(), status);
                if self.demo
                    && !wait
                    && self
                        .entries
                        .iter()
                        .filter(|e| e.person.status == Status::Confirmed)
                        .count()
                        == self.rules.total()
                    && !self
                        .entries
                        .iter()
                        .any(|e| e.person.status != Status::Confirmed && e.person.choice == choice)
                {
                    self.add("sample", "小满".into(), choice, Status::Waiting);
                }
            }
            Respond::Cancel { id } => {
                let index = mine
                    .filter(|i| self.entries[*i].person.id == id)
                    .ok_or(Error::Identity)?;
                let p = self.entries.remove(index).person;
                if matches!(p.status, Status::Confirmed | Status::Reserved)
                    && !self.openings.contains(&p.choice)
                {
                    self.openings.push(p.choice);
                }
                self.revision += 1;
                self.join_floor = self.revision;
            }
        }
        self.reconcile()
    }

    pub fn organizer(self, id: i64, token: String) -> Organizer {
        let preview = self.participant(None);
        let people: Vec<_> = self.entries.into_iter().map(|e| e.person).collect();
        let mut invitations = vec![];
        let mut invite = |choice: &Choice, person: Option<&Person>| {
            if !preview.slots.iter().any(|s| s.start == choice.slot) {
                return;
            }
            let device = match choice.device {
                Device::Android => "安卓",
                Device::Ios => "iOS",
                Device::Any => "不限设备",
            };
            let session = format!(
                "《{}》{}（北京时间）的{device}场",
                self.rules.title, choice.slot
            );
            let message = match person {
                Some(p) => format!("{}，{session}有空位了，已帮你留好。还方便参加吗？", p.name),
                None => format!("{session}空出了一个名额。有空的同事可以点链接报名。"),
            };
            invitations.push(Invitation {
                id: person.map(|p| p.id),
                message,
            });
        };
        for p in &people {
            if p.status == Status::Reserved {
                invite(&p.choice, Some(p));
            }
        }
        for choice in &self.openings {
            invite(choice, None);
        }
        Organizer {
            id,
            share: self.published.then_some(token),
            prompt: self.prompt,
            rules: self.rules,
            preview,
            people,
            invitations,
        }
    }
}

#[cfg(test)]
mod tests;

//! A small, offline Chinese grammar. Generation and edits share the same parser.
use super::{Error, Result};
use chrono::{Datelike, Days, Duration, NaiveDate, NaiveDateTime, Utc, Weekday};
use serde::{Deserialize, Serialize};

pub const EXAMPLE: &str = "下周找六个人测导出，安卓、iOS 各三个，每个时段限两人，帮我约齐";

pub fn now() -> NaiveDateTime {
    Utc::now().naive_utc() + Duration::hours(8)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Device {
    #[serde(rename = "安卓")]
    Android,
    #[serde(rename = "iOS")]
    Ios,
    #[serde(rename = "不限设备")]
    Any,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub device: Device,
    pub quota: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub title: String,
    pub start: NaiveDate,
    pub lunch: bool,
    pub per_slot: usize,
    pub groups: Vec<Group>,
}

fn number(text: &str) -> Result<usize> {
    let digit = |c: char| "零一二三四五六七八九".chars().position(|d| d == c);
    let bad = || Error::Invalid("人数请用正整数，例如 3 或三");
    let n = match text.replace('两', "二").chars().collect::<Vec<_>>()[..] {
        ['十'] => 10,
        ['十', c] => 10 + digit(c).ok_or_else(bad)?,
        [c, '十'] => digit(c).ok_or_else(bad)? * 10,
        [c, '十', d] => digit(c).ok_or_else(bad)? * 10 + digit(d).ok_or_else(bad)?,
        [c] if !c.is_ascii_digit() => digit(c).ok_or_else(bad)?,
        _ => text.parse().map_err(|_| bad())?,
    };
    if n == 0 || n > 100 {
        return Err(Error::Invalid("每组请安排 1 到 100 人"));
    }
    Ok(n)
}

fn numeric(c: char) -> bool {
    c.is_ascii_digit() || "零一二两三四五六七八九十".contains(c)
}

fn after(text: &str, key: &str) -> Result<Option<usize>> {
    let Some((_, suffix)) = text.split_once(key) else {
        return Ok(None);
    };
    let suffix = suffix.trim_start_matches(|c: char| {
        "的端组名额人数上限为至是有各要找需改成到设调留每个最多招:：".contains(c)
    });
    if suffix.starts_with(['-', '负'])
        || suffix
            .split_once('.')
            .is_some_and(|(a, b)| a.chars().all(numeric) && b.starts_with(numeric))
    {
        return Err(Error::Invalid("人数请用正整数"));
    }
    let value = suffix.split(|c: char| !numeric(c)).next().unwrap_or("");
    if value.is_empty() {
        Ok(None)
    } else {
        number(value).map(Some)
    }
}

struct Changes {
    android: Option<usize>,
    ios: Option<usize>,
    per_slot: Option<usize>,
    lunch: Option<bool>,
}

impl Changes {
    fn parse(text: &str) -> Result<Self> {
        let both = text.contains("安卓") && text.contains("ios");
        let each = if both { after(text, "各")? } else { None };
        let lunch = if text.contains("午休") || text.contains("中午") || text.contains("午餐")
        {
            if [
                "去掉",
                "排除",
                "避开",
                "取消",
                "删除",
                "不要",
                "别",
                "不排",
                "不安排",
                "跳过",
                "关闭",
                "不约",
            ]
            .iter()
            .any(|p| text.contains(p))
            {
                Some(false)
            } else if ["加上", "恢复", "保留", "开放", "加回", "也安排"]
                .iter()
                .any(|p| text.contains(p))
            {
                Some(true)
            } else {
                None
            }
        } else {
            None
        };
        Ok(Self {
            android: each.or(after(text, "安卓")?),
            ios: each.or(after(text, "ios")?),
            per_slot: after(text, "时段")?
                .or(after(text, "每场")?)
                .or(after(text, "每档")?),
            lunch,
        })
    }
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<String>()
        .to_ascii_lowercase()
        .replace("android", "安卓")
        .replace("苹果", "ios")
}

fn total(text: &str) -> Result<Option<usize>> {
    for key in ["找", "招募", "邀请", "约", "共", "需要", "招", "总人数"] {
        if let Some(n) = after(text, key)? {
            return Ok(Some(n));
        }
    }
    Ok(None)
}

fn title(prompt: &str) -> String {
    let first = prompt
        .split(['，', ',', '。', '；', ';'])
        .next()
        .unwrap_or("")
        .trim();
    for verb in ["复测", "测试", "测", "体验"] {
        if let Some((_, item)) = first.split_once(verb) {
            let item = item.trim();
            if !item.is_empty() && !item.contains("报名") {
                return format!("{item}{}", if verb == "体验" { "体验" } else { "复测" });
            }
        }
    }
    first.chars().take(40).collect()
}

impl Rules {
    pub fn generate(prompt: &str, today: NaiveDate) -> Result<Self> {
        let text = normalize(prompt);
        let parsed = Changes::parse(&text)?;
        let count = total(&text)?;
        let mut groups = vec![];
        let mut add = |device, quota| groups.push(Group { device, quota });
        match (text.contains("安卓"), text.contains("ios")) {
            (true, true) => {
                let n = count.unwrap_or(6);
                let android = parsed
                    .android
                    .unwrap_or_else(|| n.saturating_sub(parsed.ios.unwrap_or(n / 2)));
                add(Device::Android, android);
                add(
                    Device::Ios,
                    parsed.ios.unwrap_or_else(|| n.saturating_sub(android)),
                );
            }
            (true, false) => add(Device::Android, parsed.android.or(count).unwrap_or(6)),
            (false, true) => add(Device::Ios, parsed.ios.or(count).unwrap_or(6)),
            (false, false) => add(Device::Any, count.unwrap_or(6)),
        }
        let weekday = u64::from(today.weekday().num_days_from_monday());
        let offset = if text.contains("后天") {
            2
        } else if text.contains("明天") {
            1
        } else {
            let day = text
                .split_once("周")
                .and_then(|(_, rest)| rest.chars().next())
                .and_then(|c| "一二三四五六日".chars().position(|d| d == c))
                .unwrap_or(0) as u64;
            if text.contains("下周") || day <= weekday {
                7 - weekday + day
            } else {
                day - weekday
            }
        };
        let rules = Self {
            title: title(prompt),
            start: today + Days::new(offset),
            lunch: parsed.lunch.unwrap_or(true),
            per_slot: parsed.per_slot.unwrap_or(2),
            groups,
        };
        if count.is_some_and(|n| n != rules.total()) {
            return Err(Error::Invalid("分组名额和总人数对不上，请核对后再生成"));
        }
        rules.validate(today, None)?;
        Ok(rules)
    }

    pub fn revise(&mut self, prompt: &str) -> Result<()> {
        let text = normalize(prompt);
        let edit = Changes::parse(&text)?;
        let mut recognized = false;
        if let Some(lunch) = edit.lunch {
            self.lunch = lunch;
            recognized = true;
        }
        if let Some(per_slot) = edit.per_slot {
            self.per_slot = per_slot;
            recognized = true;
        }
        for (device, number) in [(Device::Android, edit.android), (Device::Ios, edit.ios)] {
            if let Some(n) = number {
                let group = self
                    .groups
                    .iter_mut()
                    .find(|g| g.device == device)
                    .ok_or(Error::Invalid("这张表里没有这个设备组"))?;
                group.quota = n;
                recognized = true;
            }
        }
        if self.groups.len() == 1
            && let Some(n) = total(&text)?
        {
            self.groups[0].quota = n;
            recognized = true;
        }
        if !recognized {
            return Err(Error::Invalid(
                "没读懂这次修改。可以说“午休别安排”或“每个时段限 3 人”，也可以直接改下方的数字",
            ));
        }
        Ok(())
    }

    pub fn validate(&self, today: NaiveDate, original: Option<NaiveDate>) -> Result<()> {
        if self.title.trim().is_empty()
            || self.title.chars().count() > 60
            || self.title.contains(char::is_control)
        {
            return Err(Error::Invalid("给报名页起个 1 到 60 字的标题"));
        }
        if (self.start < today && original != Some(self.start))
            || self.start > today + Days::new(366)
        {
            return Err(Error::Invalid("请选择从今天起一年内的日期"));
        }
        if !(1..=20).contains(&self.per_slot) {
            return Err(Error::Invalid("每个时段可以安排 1 到 20 人"));
        }
        if self.groups.is_empty()
            || self.groups.len() > 2
            || self.groups.iter().any(|g| !(1..=100).contains(&g.quota))
            || (self.groups.len() == 2
                && (self.groups[0].device == self.groups[1].device
                    || self.groups.iter().any(|g| g.device == Device::Any)))
        {
            return Err(Error::Invalid("分组不能重复，每组请安排 1 到 100 人"));
        }
        Ok(())
    }

    pub fn total(&self) -> usize {
        self.groups.iter().map(|g| g.quota).sum()
    }

    // Date + start time is the stable key. Removing lunch must never move a booking
    // onto the next item in a freshly re-numbered array.
    pub fn slots(&self) -> Vec<String> {
        let times = if self.lunch {
            &["10:00", "12:30", "15:00"][..]
        } else {
            &["10:00", "15:00"][..]
        };
        let days = self.total().div_ceil(times.len() * self.per_slot).max(2);
        let mut date = self.start;
        let mut slots = Vec::new();
        for _ in 0..days {
            for time in times {
                slots.push(format!("{date} {time}"));
            }
            date += Duration::days(1);
            while matches!(date.weekday(), Weekday::Sat | Weekday::Sun) {
                date += Duration::days(1);
            }
        }
        slots
    }
}

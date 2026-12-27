use super::*;
use chrono::NaiveDate;

fn monday() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 28).unwrap()
}

#[test]
fn reads_next_week_across_year_and_edits_without_renumbering() {
    let mut rules = Rules::generate(rules::EXAMPLE, monday()).unwrap();
    assert_eq!(rules.title, "导出复测");
    assert_eq!(rules.total(), 6);
    assert_eq!(rules.groups[0].quota, 3);
    assert_eq!(rules.groups[1].quota, 3);
    assert_eq!(rules.per_slot, 2);
    let before = rules.slots();
    assert_eq!(before[0], "2027-01-04 10:00");
    rules.revise("午休别安排").unwrap();
    rules.revise("把安卓名额改成 4 个").unwrap();
    assert_eq!(rules.total(), 7);
    assert_eq!(rules.groups[0].quota, 4);
    assert_eq!(rules.groups[1].quota, 3);
    assert_eq!(
        rules.slots(),
        before
            .into_iter()
            .filter(|s| !s.ends_with("12:30"))
            .collect::<Vec<_>>()
    );
    rules.revise("恢复午休，每个时段限 1 人").unwrap();
    assert!(rules.lunch);
    assert_eq!(rules.per_slot, 1);
    assert!(rules.slots().len() >= rules.total());
}

#[test]
fn handles_explicit_groups_unrestricted_and_single_device() {
    let rules = Rules::generate(
        "下周五找十个人测支付，Android 6 人，苹果 4 人，每场 3 人，去掉午休",
        monday(),
    )
    .unwrap();
    assert_eq!(rules.total(), 10);
    assert_eq!(rules.per_slot, 3);
    assert_eq!(rules.slots()[2], "2027-01-11 10:00");
    let mut rules = Rules::generate("明天招募十二人体验搜索，每个时段最多四人", monday()).unwrap();
    assert_eq!(rules.groups[0].device, Device::Any);
    assert_eq!(rules.total(), 12);
    assert_eq!(rules.slots()[0], "2026-12-29 10:00");
    rules.revise("把总人数改到 8 人").unwrap();
    assert_eq!(rules.total(), 8);
    let rules = Rules::generate("下周找两个人复测登录，只用 iOS", monday()).unwrap();
    assert_eq!(rules.groups.len(), 1);
    assert_eq!(rules.groups[0].device, Device::Ios);
    assert_eq!(rules.total(), 2);
}

#[test]
fn rejects_missing_numbers_and_inconsistent_limits() {
    for input in [
        "找六个人，安卓、iOS各四个",
        "找0人",
        "安卓-1人",
        "每个时段限22人",
        "iOS 2.5人",
    ] {
        assert!(Rules::generate(input, monday()).is_err(), "{input}");
    }
    let mut rules = Rules::generate(rules::EXAMPLE, monday()).unwrap();
    assert!(rules.revise("随便改一下吧").is_err());
    assert!(rules.revise("把安卓改成 0 个").is_err());
}

fn join(sheet: &mut Sheet, who: &str, choice: &Choice, wait: bool) -> Result<()> {
    sheet.respond(
        who,
        Respond::Join {
            name: who.into(),
            choice: choice.clone(),
            wait,
        },
    )
}

#[test]
fn demo_reserves_canceled_seat_until_promoted_and_drops_stale_offer() {
    let mut sheet = Sheet::new("", true).unwrap();
    sheet
        .manage(Manage::Edit {
            text: "午休别安排".into(),
        })
        .unwrap();
    let choice = Choice {
        device: Device::Android,
        slot: sheet.rules.slots()[1].clone(),
    };
    join(&mut sheet, "jun", &choice, false).unwrap();
    assert_eq!(sheet.entries.len(), 7);
    let me = sheet.participant(Some("jun")).mine.unwrap();
    sheet.respond("jun", Respond::Cancel { id: me.id }).unwrap();
    let view = sheet.participant(None);
    assert!(!view.available(&choice).unwrap());
    let id = sheet.entries.last().unwrap().person.id;
    sheet.manage(Manage::Promote { id }).unwrap();
    assert!(sheet.manage(Manage::Promote { id }).is_err());
    let admin = sheet.organizer(1, "key".into());
    assert!(admin.invitations.is_empty());
    assert_eq!(admin.people.len(), 6);
    assert!(admin.people.iter().all(|p| p.status == Status::Confirmed));
}

#[test]
fn holds_obey_both_limits_skip_ineligible_candidates_and_pass_to_next() {
    let mut sheet = Sheet::new("安卓、iOS 各1个，每个时段限1人", false).unwrap();
    let a = Choice {
        device: Device::Android,
        slot: sheet.rules.slots()[0].clone(),
    };
    let b = Choice {
        device: Device::Ios,
        slot: sheet.rules.slots()[1].clone(),
    };
    let c = Choice {
        device: Device::Ios,
        slot: a.slot.clone(),
    };
    join(&mut sheet, "a", &a, false).unwrap();
    join(&mut sheet, "b", &b, false).unwrap();
    join(&mut sheet, "c", &c, true).unwrap();
    join(&mut sheet, "d", &a, true).unwrap();
    join(&mut sheet, "e", &a, true).unwrap();
    let mine = |s: &Sheet, who| s.participant(Some(who)).mine.unwrap();
    let id = mine(&sheet, "a").id;
    sheet.respond("a", Respond::Cancel { id }).unwrap();
    assert_eq!(mine(&sheet, "c").status, Status::Waiting);
    let d = mine(&sheet, "d");
    assert_eq!(d.status, Status::Reserved);
    assert_eq!(mine(&sheet, "e").status, Status::Waiting);
    sheet.respond("d", Respond::Cancel { id: d.id }).unwrap();
    assert_eq!(mine(&sheet, "e").status, Status::Reserved);
    assert!(sheet.manage(Manage::Promote { id: d.id }).is_err());
    assert!(join(&mut sheet, "late", &a, false).is_err());
}

#[test]
fn past_holds_release_device_quota_and_keep_confirmed_schedule() {
    let mut sheet = Sheet::new("安卓、iOS 各1个，每个时段限2人", false).unwrap();
    let first = Choice {
        device: Device::Android,
        slot: sheet.rules.slots()[0].clone(),
    };
    let second = Choice {
        device: Device::Android,
        slot: sheet.rules.slots()[1].clone(),
    };
    join(&mut sheet, "signed", &first, false).unwrap();
    join(&mut sheet, "early", &first, true).unwrap();
    join(&mut sheet, "later", &second, true).unwrap();
    join(
        &mut sheet,
        "other",
        &Choice {
            device: Device::Ios,
            slot: first.slot.clone(),
        },
        false,
    )
    .unwrap();
    let id = sheet.entries[0].person.id;
    sheet.respond("signed", Respond::Cancel { id }).unwrap();
    let status = |s: &Sheet, who| s.participant(Some(who)).mine.unwrap().status;
    assert_eq!(status(&sheet, "early"), Status::Reserved);
    sheet.expire(&first.slot).unwrap();
    assert_eq!(status(&sheet, "early"), Status::Expired);
    assert_eq!(status(&sheet, "later"), Status::Reserved);
    assert_eq!(status(&sheet, "other"), Status::Confirmed);
    let admin = sheet.organizer(1, "key".into());
    assert_eq!(admin.invitations.len(), 1);
    assert!(admin.invitations[0].message.contains("later"));
}

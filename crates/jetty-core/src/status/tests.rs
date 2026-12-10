use super::*;
use crate::command::{CommandRun, FinishedCommand};

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn engine() -> StatusEngine {
    StatusEngine::new(StatusThresholds::default())
}

#[test]
fn set_thresholds_applies_to_a_running_command() {
    let run = |new: Option<StatusThresholds>| {
        let mut e = engine();
        e.apply(started(), secs(0));
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        if let Some(t) = new {
            e.set_thresholds(t);
        }
        let changed = e.tick(secs(2));
        (changed, e.status())
    };
    assert_eq!(run(None), (false, Status::Idle));
    let short = StatusThresholds {
        long_running: secs(1),
        ..StatusThresholds::default()
    };
    assert_eq!(run(Some(short)), (true, Status::Working));
}

fn report(state: ReportState, id: Option<&str>) -> StatusReport {
    StatusReport {
        state,
        id: id.map(str::to_owned),
        app: None,
        title: None,
        msg: None,
    }
}

fn rep(e: &mut StatusEngine, state: ReportState, id: Option<&str>) {
    e.apply(StatusInput::Report(report(state, id)), secs(0));
}

fn started() -> StatusInput {
    StatusInput::Command(CommandEvent::Started(CommandRun {
        text: None,
        trusted: false,
    }))
}

fn finished(exit: Option<i32>) -> StatusInput {
    StatusInput::Command(CommandEvent::Finished(FinishedCommand {
        text: None,
        trusted: false,
        exit,
    }))
}

fn prompt() -> StatusInput {
    StatusInput::Command(CommandEvent::Prompt)
}

#[test]
fn loudest_follows_declared_order() {
    use Status::*;
    assert_eq!(loudest([Working, Done, NewOutput]), Done);
    assert_eq!(loudest([]), Idle);
    assert!(NeedsYou > Failed);
    assert!(Failed > Done);
    assert!(Done > GoneQuiet);
    assert!(GoneQuiet > Working);
    assert!(Working > NewOutput);
    assert!(NewOutput > Idle);
}

#[test]
fn report_states_map() {
    let cases = [
        (ReportState::Blocked, Status::NeedsYou),
        (ReportState::Error, Status::Failed),
        (ReportState::Done, Status::Done),
        (ReportState::Working, Status::Working),
        (ReportState::Idle, Status::Idle),
    ];
    for (state, want) in cases {
        let mut e = engine();
        rep(&mut e, state, None);
        assert_eq!(e.status(), want, "{state:?}");
    }
    let mut e = engine();
    let mut r = report(ReportState::Working, None);
    r.msg = Some("compiling".into());
    assert!(e.apply(StatusInput::Report(r), secs(0)));
    assert_eq!(e.message(), Some("compiling"));
}

#[test]
fn records_combine_loudest_and_clear_subtrees() {
    let mut e = engine();
    rep(&mut e, ReportState::Idle, None);
    rep(&mut e, ReportState::Blocked, Some("build/test"));
    assert_eq!(e.status(), Status::NeedsYou);
    rep(&mut e, ReportState::Working, Some("build"));
    rep(&mut e, ReportState::Clear, Some("build"));
    assert_eq!(e.status(), Status::Idle);
    rep(&mut e, ReportState::Blocked, Some("a"));
    rep(&mut e, ReportState::Working, Some("b/c"));
    rep(&mut e, ReportState::Clear, None);
    assert_eq!(e.status(), Status::Idle);
    assert!(e.records.is_empty());
}

#[test]
fn clear_by_prefix_keeps_siblings_with_a_shared_prefix() {
    let mut e = engine();
    rep(&mut e, ReportState::Blocked, Some("build2"));
    rep(&mut e, ReportState::Working, Some("build/x"));
    rep(&mut e, ReportState::Clear, Some("build"));
    assert_eq!(e.status(), Status::NeedsYou);
}

#[test]
fn report_replaces_whole_record() {
    let mut e = engine();
    let mut r = report(ReportState::Working, Some("x"));
    r.msg = Some("one".into());
    e.apply(StatusInput::Report(r), secs(0));
    assert_eq!(e.message(), Some("one"));
    assert!(e.apply(
        StatusInput::Report(report(ReportState::Working, Some("x"))),
        secs(1)
    ));
    assert_eq!(e.message(), None);
}

#[test]
fn app_and_title_come_from_root_or_nearest() {
    let mut e = engine();
    let mut r = report(ReportState::Working, Some("a/b/c"));
    r.app = Some("deep".into());
    e.apply(StatusInput::Report(r), secs(0));
    let mut r = report(ReportState::Working, Some("a"));
    r.app = Some("near".into());
    r.title = Some("child title".into());
    e.apply(StatusInput::Report(r), secs(0));
    assert_eq!(e.app(), Some("near"));
    assert_eq!(e.title(), None);
    let mut r = report(ReportState::Idle, None);
    r.app = Some("root".into());
    r.title = Some("T".into());
    e.apply(StatusInput::Report(r), secs(0));
    assert_eq!(e.app(), Some("root"));
    assert_eq!(e.title(), Some("T"));
}

fn full_report(state: ReportState, id: Option<&str>, title: &str, app: &str) -> StatusInput {
    let mut r = report(state, id);
    r.title = Some(title.into());
    r.app = Some(app.into());
    StatusInput::Report(r)
}

#[test]
fn a_record_that_outlives_its_program_frees_the_title_and_the_bell() {
    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
    e.apply(StatusInput::ForegroundShell(true), secs(2));
    e.apply(StatusInput::Seen, secs(3));
    e.apply(StatusInput::ForegroundShell(false), secs(4));
    assert!(e.apply(StatusInput::Bell, secs(5)));
    assert_eq!(e.status(), Status::NeedsYou);
    assert_eq!(e.title(), None);
    assert_eq!(e.app(), None);
}

#[test]
fn a_later_program_is_not_silenced_by_an_unseen_result() {
    for via_prompt in [false, true] {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
        e.apply(
            if via_prompt {
                prompt()
            } else {
                StatusInput::ForegroundShell(true)
            },
            secs(2),
        );
        assert_eq!(e.status(), Status::Done);
        e.apply(StatusInput::ForegroundShell(false), secs(3));
        assert!(e.apply(StatusInput::Bell, secs(4)));
        assert_eq!(e.status(), Status::NeedsYou);
        assert_eq!(e.title(), None);
        assert_eq!(e.app(), None);
        e.apply(StatusInput::UserInput, secs(5));
        assert!(e.apply(StatusInput::Notification("n".into()), secs(6)));
        e.apply(StatusInput::UserInput, secs(7));
        assert_eq!(e.status(), Status::Done);
        assert!(e.apply(StatusInput::Seen, secs(8)));
        assert_eq!(e.status(), Status::Idle);
        assert!(e.records.is_empty());
    }
}

#[test]
fn an_idle_record_goes_when_the_shell_returns() {
    for via_prompt in [false, true] {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(false), secs(0));
        e.apply(full_report(ReportState::Idle, None, "X", "agent"), secs(1));
        assert_eq!(e.title(), Some("X"));
        e.apply(
            if via_prompt {
                prompt()
            } else {
                StatusInput::ForegroundShell(true)
            },
            secs(2),
        );
        assert_eq!(e.title(), None);
        assert_eq!(e.app(), None);
        assert!(e.records.is_empty());
    }
}

#[test]
fn a_title_the_shells_return_drops_counts_as_a_change() {
    for via_prompt in [false, true] {
        for state in [ReportState::Idle, ReportState::Done] {
            let mut e = engine();
            e.apply(StatusInput::ForegroundShell(false), secs(0));
            e.apply(full_report(state, None, "X", "agent"), secs(1));
            let changed = e.apply(
                if via_prompt {
                    prompt()
                } else {
                    StatusInput::ForegroundShell(true)
                },
                secs(2),
            );
            assert!(changed, "{state:?} via_prompt={via_prompt}");
            assert_eq!(e.title(), None);
        }
    }
}

#[test]
fn a_report_over_a_result_is_a_live_record_again() {
    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
    e.apply(StatusInput::ForegroundShell(true), secs(2));
    assert_eq!(e.title(), None);
    e.apply(StatusInput::ForegroundShell(false), secs(3));
    e.apply(
        full_report(ReportState::Working, None, "Y", "agent2"),
        secs(4),
    );
    assert_eq!(e.title(), Some("Y"));
    assert_eq!(e.app(), Some("agent2"));
    assert!(!e.apply(StatusInput::Bell, secs(5)));
    // Seen with a program in the foreground does not remove a live record.
    e.apply(full_report(ReportState::Done, None, "Z", "a"), secs(6));
    e.apply(StatusInput::Seen, secs(7));
    assert_eq!(e.status(), Status::Idle);
    assert_eq!(e.title(), Some("Z"));
}

#[test]
fn a_result_keeps_its_message_until_seen_and_a_child_carries_no_app() {
    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    let mut r = report(ReportState::Error, Some("a/b"));
    r.app = Some("child".into());
    r.msg = Some("boom".into());
    e.apply(StatusInput::Report(r), secs(1));
    assert_eq!(e.app(), Some("child"));
    e.apply(StatusInput::ForegroundShell(true), secs(2));
    assert_eq!(e.app(), None);
    assert_eq!(e.status(), Status::Failed);
    assert_eq!(e.message(), Some("boom"));
    assert!(e.apply(StatusInput::Seen, secs(3)));
    assert_eq!(e.message(), None);
    assert_eq!(e.status(), Status::Idle);
}

#[test]
fn a_status_printed_at_the_prompt_is_kept_until_the_shells_next_return() {
    for via_prompt in [false, true] {
        let mut e = engine();
        e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
        assert_eq!(e.title(), Some("X"));
        assert_eq!(e.status(), Status::Done);
        e.apply(StatusInput::Output, secs(2));
        assert_eq!(e.title(), Some("X"));
        e.apply(StatusInput::ForegroundShell(false), secs(3));
        assert!(!e.apply(StatusInput::Bell, secs(4)));
        e.apply(
            if via_prompt {
                prompt()
            } else {
                StatusInput::ForegroundShell(true)
            },
            secs(5),
        );
        assert_eq!(e.title(), None);
        assert_eq!(e.status(), Status::Done);
    }
    // Seen with the shell in the foreground removes a Done record.
    let mut e = engine();
    e.apply(full_report(ReportState::Done, None, "X", "agent"), secs(1));
    assert!(e.apply(StatusInput::Seen, secs(2)));
    assert!(e.records.is_empty());
}

#[test]
fn record_cap_evicts_least_recently_updated() {
    let mut e = engine();
    for i in 0..=MAX_RECORDS {
        rep(&mut e, ReportState::Working, Some(&format!("id{i}")));
    }
    assert_eq!(e.records.len(), MAX_RECORDS);
    assert!(e.records.iter().all(|r| r.id.as_deref() != Some("id0")));
    assert!(e.records.iter().any(|r| r.id.as_deref() == Some("id1")));
}

#[test]
fn shell_foreground_drops_working_and_blocked_keeps_done() {
    for via_prompt in [false, true] {
        let drop_it = |e: &mut StatusEngine| {
            let input = if via_prompt {
                prompt()
            } else {
                StatusInput::ForegroundShell(true)
            };
            e.apply(input, secs(1));
        };
        let mut e = engine();
        rep(&mut e, ReportState::Working, None);
        drop_it(&mut e);
        assert_eq!(e.status(), Status::Idle);
        let mut e = engine();
        rep(&mut e, ReportState::Blocked, Some("p"));
        drop_it(&mut e);
        assert_eq!(e.status(), Status::Idle);
        let mut e = engine();
        rep(&mut e, ReportState::Done, None);
        drop_it(&mut e);
        assert_eq!(e.status(), Status::Done);
    }
}

#[test]
fn seen_clears_done_failed_new_output_but_not_blocked() {
    let mut e = engine();
    rep(&mut e, ReportState::Done, Some("a"));
    rep(&mut e, ReportState::Error, Some("b"));
    e.apply(StatusInput::Visible(false), secs(0));
    e.apply(StatusInput::Output, secs(0));
    assert_eq!(e.status(), Status::Failed);
    assert!(e.apply(StatusInput::Seen, secs(1)));
    assert_eq!(e.status(), Status::Idle);
    rep(&mut e, ReportState::Blocked, Some("c"));
    e.apply(StatusInput::Seen, secs(2));
    assert_eq!(e.status(), Status::NeedsYou);
}

#[test]
fn long_command_becomes_working_then_done_or_failed() {
    for (exit, want) in [
        (Some(0), Status::Done),
        (Some(2), Status::Failed),
        (None, Status::Done),
    ] {
        let mut e = engine();
        e.apply(StatusInput::ForegroundShell(true), secs(0));
        e.apply(started(), secs(0));
        e.apply(
            StatusInput::ForegroundShell(false),
            Duration::from_millis(500),
        );
        assert_eq!(e.next_deadline(), Some(secs(10)));
        assert!(!e.tick(secs(9)));
        assert_eq!(e.status(), Status::Idle);
        assert!(e.tick(secs(10)));
        assert_eq!(e.status(), Status::Working);
        assert!(e.apply(finished(exit), secs(12)));
        assert_eq!(e.status(), want, "{exit:?}");
    }
}

#[test]
fn command_without_foreground_program_never_works() {
    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(true), secs(0));
    e.apply(started(), secs(0));
    assert_eq!(e.next_deadline(), None);
    assert!(!e.tick(secs(60)));
    assert_eq!(e.status(), Status::Idle);
    assert!(e.apply(StatusInput::ForegroundShell(false), secs(70)));
    assert_eq!(e.status(), Status::Working);
    // Finished while no program was ever seen leaves nothing.
    let mut e = engine();
    e.apply(started(), secs(0));
    e.apply(finished(Some(0)), secs(60));
    assert_eq!(e.status(), Status::Idle);
}

#[test]
fn short_command_leaves_no_status() {
    let mut e = engine();
    e.apply(started(), secs(0));
    e.apply(StatusInput::ForegroundShell(false), secs(1));
    e.apply(finished(Some(1)), secs(3));
    assert_eq!(e.status(), Status::Idle);
}

#[test]
fn busy_then_quiet_is_gone_quiet() {
    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    for s in 0..=3 {
        e.apply(StatusInput::Output, secs(s));
    }
    assert_eq!(e.next_deadline(), Some(secs(33)));
    assert!(!e.tick(secs(32)));
    assert!(e.tick(secs(33)));
    assert_eq!(e.status(), Status::GoneQuiet);
    assert!(e.apply(StatusInput::Output, secs(34)));
    assert_eq!(e.status(), Status::Idle);

    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    e.apply(StatusInput::Output, secs(0));
    e.tick(secs(40));
    assert_eq!(e.status(), Status::Idle);

    let mut e = engine();
    for s in 0..=3 {
        e.apply(StatusInput::Output, secs(s));
    }
    e.tick(secs(100));
    assert_eq!(e.status(), Status::Idle);

    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    for s in 0..=3 {
        e.apply(StatusInput::Output, secs(s));
    }
    e.tick(secs(33));
    assert!(e.apply(StatusInput::UserInput, secs(34)));
    assert_eq!(e.status(), Status::Idle);
}

#[test]
fn output_while_hidden_is_new_output() {
    let mut e = engine();
    e.apply(StatusInput::Visible(false), secs(0));
    assert!(e.apply(StatusInput::Output, secs(1)));
    assert_eq!(e.status(), Status::NewOutput);
    assert!(e.apply(StatusInput::Seen, secs(2)));
    assert_eq!(e.status(), Status::Idle);

    let mut e = engine();
    e.apply(StatusInput::Visible(true), secs(0));
    assert!(!e.apply(StatusInput::Output, secs(1)));
    assert_eq!(e.status(), Status::Idle);
}

#[test]
fn notification_and_bell_need_a_program_and_no_7501() {
    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(true), secs(0));
    assert!(!e.apply(StatusInput::Bell, secs(1)));
    assert_eq!(e.status(), Status::Idle);

    e.apply(StatusInput::ForegroundShell(false), secs(2));
    assert!(e.apply(StatusInput::Bell, secs(3)));
    assert_eq!(e.status(), Status::NeedsYou);
    assert!(e.apply(StatusInput::UserInput, secs(4)));
    assert_eq!(e.status(), Status::Idle);

    assert!(e.apply(StatusInput::Notification("t: b".into()), secs(5)));
    assert_eq!(e.status(), Status::NeedsYou);
    assert_eq!(e.message(), Some("t: b"));
    e.apply(StatusInput::UserInput, secs(6));
    assert_eq!(e.message(), None);

    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    rep(&mut e, ReportState::Idle, Some("x"));
    assert!(!e.apply(StatusInput::Bell, secs(1)));
    assert!(!e.apply(StatusInput::Notification("n".into()), secs(1)));
    assert_eq!(e.status(), Status::Idle);
}

#[test]
fn bell_works_again_once_records_are_cleared() {
    let mut e = engine();
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    rep(&mut e, ReportState::Working, Some("x"));
    assert!(!e.apply(StatusInput::Bell, secs(1)));
    assert_eq!(e.status(), Status::Working);
    rep(&mut e, ReportState::Clear, None);
    assert!(e.apply(StatusInput::Bell, secs(2)));
    assert_eq!(e.status(), Status::NeedsYou);
}

#[test]
fn next_deadline_is_earliest_pending_timer() {
    let mut e = engine();
    assert_eq!(e.next_deadline(), None);
    e.apply(StatusInput::ForegroundShell(false), secs(0));
    for s in 0..=3 {
        e.apply(StatusInput::Output, secs(s));
    }
    assert_eq!(e.next_deadline(), Some(secs(33)));
    e.apply(started(), secs(4));
    assert_eq!(e.next_deadline(), Some(secs(33)));
    e.apply(StatusInput::ForegroundShell(false), secs(4));
    assert_eq!(e.next_deadline(), Some(secs(14)));
    e.tick(secs(14));
    assert_eq!(e.next_deadline(), Some(secs(33)));
}

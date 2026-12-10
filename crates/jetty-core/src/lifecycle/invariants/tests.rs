//! The invariant check's own test, and random operations held to the invariants.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};

use super::random::{Rng, STEPS, Seen, apply, draw, loaded};
use crate::context::RepoId;
use crate::ids::{TerminalId, WorkspaceId};
use crate::lifecycle::Model;
use crate::lifecycle::test_support::{two_windows, w};
use crate::model::Workspace;

type Break = fn(&mut Model, WorkspaceId, WorkspaceId);

fn wk(m: &mut Model, ws: WorkspaceId) -> &mut Workspace {
    m.workspaces.get_mut(&ws).expect("a live workspace")
}

#[test]
fn check_invariants_catches_each_rule() {
    let cases: [(u8, &str, Break); 12] = [
        (1, "a workspace in no window, not listed", |m, a, _| {
            wk(m, a).shown_in = None;
        }),
        (1, "a shown workspace listed as detached", |m, _, b| {
            m.detached.push(b);
        }),
        (1, "a detached workspace listed twice", |m, a, _| {
            wk(m, a).shown_in = None;
            m.detached.extend([a, a]);
        }),
        (1, "an unknown workspace listed as detached", |m, _, _| {
            m.detached.push(WorkspaceId::from(999));
        }),
        (2, "two workspaces in one window", |m, _, b| {
            wk(m, b).shown_in = Some(w(1));
        }),
        (3, "an active tab past the last", |m, a, _| {
            wk(m, a).active_tab = 2;
        }),
        (3, "a workspace with no tab", |m, a, b| {
            let tab = wk(m, b).tabs.pop().expect("b's tab");
            wk(m, a).tabs.push(tab);
        }),
        (4, "a focus outside its tab", |m, a, _| {
            let other = wk(m, a).tabs[1].focused;
            wk(m, a).tabs[0].focused = other;
        }),
        (5, "a live terminal no workspace holds", |m, _, _| {
            let mut info = m.terminals.values().next().expect("a terminal").clone();
            info.id = TerminalId::from(999);
            m.terminals.insert(info.id, info);
        }),
        (5, "a terminal held twice", |m, a, b| {
            let tab = wk(m, a).tabs[1].clone();
            wk(m, b).tabs.push(tab);
        }),
        (5, "a held terminal that is not live", |m, a, _| {
            let t = wk(m, a).tabs[1].focused;
            m.terminals.remove(&t);
        }),
        (6, "two workspaces of one repo", |m, a, b| {
            for ws in [a, b] {
                wk(m, ws).repo = Some(RepoId::new("/r/jetty/.git".into()));
            }
        }),
    ];
    let mut missed = Vec::new();
    for (rule, what, broken) in cases {
        let (mut m, a, b) = two_windows();
        m.check_invariants();
        broken(&mut m, a, b);
        let caught = panic::catch_unwind(AssertUnwindSafe(|| m.check_invariants()));
        let message = caught.err().map_or_default(|p| message_of(&*p));
        if !message.starts_with(&format!("invariant {rule} ")) {
            missed.push(format!("rule {rule}, {what}: {message:?}"));
        }
    }
    assert!(missed.is_empty(), "not caught: {missed:#?}");
}

fn message_of(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[test]
fn random_operations_keep_the_invariants() {
    for seed in [1, 2, 3, 0x5EED] {
        let mut m = Model::new((1..=3).map(loaded).collect());
        let mut rng = Rng(seed);
        let mut seen = Seen::default();
        let mut log = Vec::new();
        for step in 0..STEPS {
            let (op, args) = draw(&mut rng, &m, &mut seen, step);
            log.push(format!("{op} {args:?}"));
            let run = panic::catch_unwind(AssertUnwindSafe(|| {
                apply(&mut m, op, args);
                m.check_invariants();
            }));
            if let Err(p) = run {
                let last = log[log.len().saturating_sub(6)..].join("\n");
                panic!(
                    "seed {seed:#x}, step {step}: {}\nlast operations:\n{last}",
                    message_of(&*p)
                );
            }
        }
    }
}

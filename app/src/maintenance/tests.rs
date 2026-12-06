#![expect(
    clippy::unwrap_used,
    reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
)]
use super::*;

#[test]
fn each_demo_step_can_fail_retry_and_succeed() {
    let mut progress = Progress::default();
    for index in 0..STEPS.len() {
        assert_eq!(progress.current(), Some(index));
        assert_eq!(progress.shown_completed(), index);
        assert!(!progress.advance());
        assert!(progress.mark(Outcome::Failure));
        assert!(!progress.advance());
        assert!(!progress.mark(Outcome::Success));
        assert!(progress.retry());
        while progress.current() != Some(index) {
            assert!(progress.mark(Outcome::Success));
            assert!(progress.advance());
        }
        assert!(progress.mark(Outcome::Success));
        assert_eq!(progress.shown_completed(), index + 1);
        assert!(progress.advance());
    }
    assert_eq!(progress.current(), None);
    assert_eq!(progress.fraction(), 1.);
    assert_eq!(progress.previous(), Some(STEPS.len() - 1));
    assert_eq!(progress.next(), None);
}

/// A failed preparation repeats itself: its confirmation is only worth
/// offering again once the policy is known. A failed recovery repeats the
/// cable, because USB has to come back before the installation can go on.
#[test]
fn a_risky_stage_that_failed_repeats_what_it_depends_on() {
    let mut progress = Progress::default();
    while progress.current() != Some(PREPARATION) {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    assert!(progress.mark(Outcome::Failure));
    assert!(!progress.advance());
    assert!(progress.retry());
    assert_eq!(progress.current(), Some(PREPARATION));

    while progress.current() != Some(RECONNECT) {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    assert!(progress.mark(Outcome::Failure));
    assert!(progress.retry());
    assert_eq!(progress.current(), Some(RECONNECT));
}

#[test]
fn valid_saved_vin_advances_and_exposes_neighbors() {
    let mut progress = Progress::live();
    assert_eq!(progress.current(), Some(VIN));
    assert_eq!(progress.previous(), None);
    assert_eq!(progress.next(), Some(USB_DEVICE));
    assert!(progress.sync_vin(true));
    assert_eq!(progress.status(VIN), Outcome::Success);
    assert_eq!(progress.current(), Some(USB_DEVICE));
    assert_eq!(progress.previous(), Some(VIN));
    assert!(!progress.sync_vin(true));
    assert!(progress.sync_vin(false));
    assert_eq!(progress.current(), Some(VIN));
}

#[test]
fn firmware_denial_and_already_present_have_distinct_paths() {
    let mut inventory = Progress::default();
    for _ in 0..INVENTORY {
        assert!(!inventory.mark(Outcome::Denied));
        assert!(inventory.mark(Outcome::Success));
        assert!(inventory.advance());
    }
    let mut denied = inventory;
    while denied.current() != Some(ADMISSION) {
        assert!(denied.mark(Outcome::Success));
        assert!(denied.advance());
    }
    assert!(denied.mark(Outcome::Denied));
    assert!(!denied.retry());
    assert!(!denied.advance());
    assert!(denied.review_packages_after_denial());
    assert_eq!(denied.current(), Some(APK_READ));

    assert!(inventory.mark(Outcome::AlreadyPresent));
    assert!(inventory.advance());
    assert_eq!(inventory.current(), Some(SUMMARY));
    assert!(inventory.outcomes[PREPARATION..=APP_CHECK]
        .iter()
        .all(|&status| status == Outcome::Skipped));
}

/// A head unit whose installer already answers skips the preparation, the
/// reconnection and the verification: those are the demo's simulation of a
/// firmware that had to be changed.
#[test]
fn an_answering_installer_skips_the_firmware_stages() {
    let mut progress = Progress::default();
    while progress.current() != Some(PREPARATION) {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    let mut prepared = progress;
    assert!(prepared.mark(Outcome::Success));
    assert!(prepared.advance());
    for kind in [StepKind::Reconnect, StepKind::InstallerVerify] {
        assert!(prepared.kind() == Some(kind));
        assert!(prepared.mark(Outcome::Success));
        assert!(prepared.advance());
    }
    assert_eq!(prepared.current(), Some(ADMISSION));

    assert!(progress.mark(Outcome::AlreadyPresent));
    assert!(progress.advance());
    assert_eq!(progress.current(), Some(ADMISSION));
    assert!(progress.outcomes[PREPARATION + 1..ADMISSION]
        .iter()
        .all(|&status| status == Outcome::Skipped));
}

#[test]
fn retry_reuses_a_confirmed_recovery_and_rechecks_packages_before_reinstalling() {
    let mut progress = Progress::default();
    for _ in 0..RECONNECT + 1 {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    assert!(progress.kind() == Some(StepKind::InstallerVerify));
    assert!(progress.mark(Outcome::Failure));
    assert!(progress.retry());
    assert_eq!(progress.current(), Some(RECONNECT));
    assert_eq!(progress.status(RECONNECT - 1), Outcome::Success);

    while progress.kind() != Some(StepKind::Install) {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    assert!(progress.mark(Outcome::Failure));
    assert!(progress.retry());
    assert_eq!(progress.current(), Some(INVENTORY));
    assert_eq!(progress.status(APK_READ), Outcome::Success);
}

fn walk_live_to(step: usize) -> Progress {
    let mut progress = Progress::live();
    while progress.current() != Some(step) {
        if progress.outcome() == Outcome::Pending {
            progress.mark(Outcome::Success);
        }
        assert!(progress.advance());
    }
    progress
}

/// The stages a live run never performs stay out of its list even when
/// everything is already installed and the run jumps ahead.
#[test]
fn a_live_run_keeps_its_hidden_steps_hidden_when_everything_is_present() {
    let mut progress = walk_live_to(INVENTORY);
    assert!(progress.mark(Outcome::AlreadyPresent));
    assert!(progress.advance());
    assert_eq!(progress.current(), Some(SUMMARY));
    assert_eq!(progress.shown().len(), STEPS.len() - 3);
    assert_eq!(progress.number(SUMMARY), STEPS.len() - 3);
    assert_eq!(progress.status(PREPARATION), Outcome::Skipped);
    assert_eq!(progress.status(RECONNECT), Outcome::Skipped);
    assert_eq!(progress.status(TRANSFER), Outcome::Unavailable);
}

/// The neighbours a step names are the ones listed beside it.
#[test]
fn the_neighbours_of_a_live_step_are_shown_steps() {
    let progress = walk_live_to(PREPARATION);
    assert_eq!(progress.previous(), Some(INVENTORY));
    assert_eq!(progress.next(), Some(RECONNECT));
    let progress = walk_live_to(INSTALL);
    assert_eq!(progress.previous(), Some(RECONNECT));
    assert_eq!(progress.number(INSTALL), PREPARATION + 3);
    assert_eq!(progress.status(PREPARATION), Outcome::Success);
    // The demo lists every step, so its neighbours are adjacent.
    let demo = Progress::default();
    assert_eq!(demo.previous(), None);
    assert_eq!(demo.next(), Some(USB_DEVICE));
}

#[test]
fn live_workflow_keeps_all_steps_and_does_not_complete_unavailable_actions() {
    let mut progress = Progress::live();
    assert_eq!(STEPS.len(), 15);
    while progress.current() != Some(INVENTORY) {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    while progress.current() != Some(APP_CHECK) {
        if progress.outcome() == Outcome::Pending {
            assert!(progress.mark(Outcome::Success));
        }
        assert!(progress.advance());
    }
    // The verification, transfer and approval stages need the firmware
    // installer API, so they are never completed live.
    assert_eq!(progress.status(RECONNECT), Outcome::Success);
    assert_eq!(progress.status(ADMISSION), Outcome::Unavailable);
    assert!(!progress.mark(Outcome::Skipped));
    assert!(progress.mark(Outcome::Failure));
    assert!(progress.show_summary());
    assert_eq!(progress.current(), Some(SUMMARY));
    assert!(progress.shown_completed() < progress.shown().len());
    progress.reset_files();
    assert_eq!(progress.current(), Some(APK_READ));
    assert_eq!(progress.status(INVENTORY), Outcome::Pending);
}

/// The two stages a live run performs itself are the permission check and
/// the installation; everything between them needs the firmware API.
#[test]
fn live_workflow_runs_every_install_stage_after_the_versions_differ() {
    let mut progress = Progress::live();
    // The hidden stages are not needed, but they are still ahead of the
    // run, so they do not count as completed yet.
    assert_eq!(progress.shown_completed(), 0);
    progress.sync_vin(true);
    while progress.current() != Some(INVENTORY) {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    assert!(progress.mark(Outcome::Success));
    assert!(progress.advance());

    let mut ran = Vec::new();
    while progress.current() != Some(APP_CHECK) {
        let step = progress.current().unwrap();
        assert_eq!(
            progress.outcome(),
            Outcome::Pending,
            "The live workflow stopped at step {}",
            step + 1
        );
        ran.push(STEPS[step].kind());
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    assert_eq!(
        ran,
        [
            StepKind::Preparation,
            StepKind::Reconnect,
            StepKind::Install
        ]
    );

    assert!(progress.mark(Outcome::Success));
    assert!(progress.advance());
    assert!(progress.mark(Outcome::Success));
    assert!(progress.advance());
    assert_eq!(progress.current(), None);
    assert_eq!(progress.shown_completed(), progress.shown().len());
    assert_eq!(progress.shown().len(), STEPS.len() - 3);
    assert_eq!(progress.fraction(), 1.);
}

#[test]
fn a_live_retry_keeps_the_firmware_api_stages_unavailable() {
    let mut progress = Progress::live();
    while progress.current() != Some(INSTALL) {
        if progress.outcome() == Outcome::Pending {
            assert!(progress.mark(Outcome::Success));
        }
        assert!(progress.advance());
    }
    assert!(progress.mark(Outcome::Failure));
    assert!(progress.retry());
    assert_eq!(progress.current(), Some(INVENTORY));
    assert_eq!(progress.status(RECONNECT), Outcome::Pending);
    assert_eq!(progress.status(ADMISSION), Outcome::Unavailable);
    assert_eq!(progress.status(PREPARATION), Outcome::Pending);
}

#[test]
fn a_version_mismatch_retries_verification_without_repeating_installation() {
    let mut progress = Progress::live();
    while progress.current() != Some(APP_CHECK) {
        assert!(progress.mark(Outcome::Success));
        assert!(progress.advance());
    }
    assert!(progress.mark(Outcome::Failure));
    assert!(progress.retry());
    assert_eq!(progress.current(), Some(APP_CHECK));
    assert_eq!(progress.status(INSTALL), Outcome::Success);
}

/// A blocked preparation retries its own check, and the run does not move
/// past it: the confirmation is the only way forward, and it belongs to
/// the step that found the block.
#[test]
fn a_blocked_preparation_retries_its_own_check() {
    let mut progress = walk_live_to(PREPARATION);
    assert!(progress.mark(Outcome::Failure));
    assert!(!progress.advance());
    assert_eq!(progress.retry_start(), Some(PREPARATION));
    assert!(progress.retry());
    assert_eq!(progress.current(), Some(PREPARATION));
    assert_eq!(progress.outcome(), Outcome::Pending);
    // The recovery is not hidden: the preparation's restart can drop USB, and
    // the operator has to walk it back before the installation.
    assert_eq!(progress.status(RECONNECT), Outcome::Pending);
}

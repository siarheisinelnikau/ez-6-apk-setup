//! The state of the one step that changes the head unit.
//!
//! **Prepare for installation** is three iterations, and the card draws one
//! row for each:
//!
//! 1. **ADB install block** — read the firmware policy and the active Android
//!    user. Read-only, and it runs on its own: nothing is owed to the
//!    operator before this answer.
//! 2. **Android settings** — plant the firmware setting that raises a system
//!    shell, and remove it again.
//! 3. **Install policy** — write `sys.config.app_install_disabled` through
//!    that shell.
//!
//! Iteration 1 decides whether 2 and 3 are owed at all. A head unit whose
//! firmware already allows installation skips both, and the card says so.
//!
//! Iterations 2 and 3 are one confirmed pass: a single approval, one worker,
//! and the commands that plant the payload, feed the raised shell and settle
//! the setting. The cleanup is what makes the pass safe to interrupt — a pass
//! cut short with the setting armed would be replayed by zygote at every start.
//! A head unit that once came up with a black screen and no ADB is why the
//! cleanup is a command of its own, not a second call to the shell.
//!
//! A successful pass ends with the framework restart the recipe ends with,
//! after the read-back: the restart applies what was written, and an answer it
//! does not give has not un-written the policy or the removal. A pass that
//! failed leaves the framework alone.
//!
//! What the pass does not give is a rollback: it writes, reads back and
//! reports, and the verdict is the read-back. A pass that left the setting
//! armed says so on the card instead of hiding it, and the run stays on the
//! step until the cleanup is confirmed.
//!
//! Nothing here knows about the window: the app records what the head unit
//! answered, and the card reads it back.

use super::Outcome;

/// What iteration 1 found on the head unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Policy {
    /// The check has not answered yet.
    #[default]
    Unread,
    /// The firmware allows installation over ADB and user 0 is active.
    Allowed,
    /// The firmware refuses installation over ADB.
    Blocked,
    /// The policy allows installation, but the setting that raises the system
    /// shell is still armed from an earlier pass.
    Residue,
    /// The setting holds a value this program did not write. It is not ours to
    /// delete.
    Foreign,
    /// A cleanup was confirmed, but the install policy changed before it ran.
    Changed,
    /// The policy is off and the setting is clean, but the framework restart
    /// was refused.
    RestartRefused,
    /// The head unit answered something this program cannot read.
    Unconfirmed,
    /// The shell is not authorized, or the active user is not user 0.
    UserUnavailable,
}

impl Policy {
    /// Whether the two operations are owed: a refusal asks for both, and a
    /// residue asks for the cleanup.
    pub const fn owed(self) -> bool {
        matches!(self, Self::Blocked | Self::Residue)
    }
}

/// What iterations 2 and 3 ended as. Each one reports its own outcome,
/// because the card names them separately and a residue in one is not a
/// verdict on the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Operations {
    pub android_settings: Outcome,
    pub install_policy: Outcome,
}

impl Operations {
    /// Neither operation ran.
    pub const fn not_run() -> Self {
        Self {
            android_settings: Outcome::Pending,
            install_policy: Outcome::Pending,
        }
    }

    /// The firmware did not ask for either operation.
    pub const fn skipped() -> Self {
        Self {
            android_settings: Outcome::Skipped,
            install_policy: Outcome::Skipped,
        }
    }

    /// The outcome of one iteration, for the card.
    pub fn get(self, index: usize) -> Outcome {
        if index == 0 {
            self.android_settings
        } else {
            self.install_policy
        }
    }
}

/// The three iterations of the preparation step.
#[derive(Clone, Copy)]
pub struct Preparation {
    /// Iteration 1: the firmware policy and the active Android user.
    pub policy: Policy,
    /// Iterations 2 and 3, one confirmed pass.
    pub operations: Operations,
}

impl Default for Preparation {
    fn default() -> Self {
        Self::new()
    }
}

impl Preparation {
    /// A preparation that has answered nothing.
    pub const fn new() -> Self {
        Self {
            policy: Policy::Unread,
            operations: Operations::not_run(),
        }
    }

    /// Iteration 1 answered. An allowed policy means the two operations are
    /// not owed, and a refusal means they are.
    pub fn record_policy(&mut self, policy: Policy) {
        self.policy = policy;
        self.operations = if policy.owed() {
            Operations::not_run()
        } else {
            Operations::skipped()
        };
    }

    /// The confirmed pass answered. A payload left armed after the cleanup is
    /// a failure of iteration 2 even though iteration 3 is the one that was
    /// supposed to change.
    pub fn record_operations(&mut self, android_settings: Outcome, install_policy: Outcome) {
        self.operations = Operations {
            android_settings,
            install_policy,
        };
    }

    /// Whether the window may offer the confirmation for the two operations.
    /// A failed cleanup is owed again even when the policy itself was written:
    /// the payload is the part that must not stay armed.
    pub const fn awaiting_confirmation(&self) -> bool {
        matches!(self.policy, Policy::RestartRefused)
            || (self.policy.owed()
                && (matches!(self.operations.android_settings, Outcome::Failure)
                    || !matches!(
                        self.operations.install_policy,
                        Outcome::Success | Outcome::Skipped
                    )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refusal and a residue owe the operator the pass: an allowed policy
    /// skips it, and an unreadable one has said nothing yet.
    #[test]
    fn only_a_refusal_or_a_residue_owes_the_operations() {
        assert!(Policy::Blocked.owed());
        assert!(Policy::Residue.owed());
        assert!(!Policy::Foreign.owed());
        assert!(!Policy::Changed.owed());
        assert!(!Policy::RestartRefused.owed());
        assert!(!Policy::Allowed.owed());
        assert!(!Policy::Unconfirmed.owed());
        assert!(!Policy::UserUnavailable.owed());
    }

    /// An allowed policy skips both iterations, and a refusal leaves them
    /// waiting for the confirmation.
    #[test]
    fn the_policy_decides_whether_the_operations_are_owed() {
        let mut preparation = Preparation::new();
        assert!(!preparation.awaiting_confirmation());
        assert_eq!(preparation.operations.get(0), Outcome::Pending);

        preparation.record_policy(Policy::Allowed);
        assert_eq!(preparation.operations, Operations::skipped());
        assert!(!preparation.awaiting_confirmation());

        preparation.record_policy(Policy::Blocked);
        assert_eq!(preparation.operations, Operations::not_run());
        assert!(preparation.awaiting_confirmation());

        preparation.record_policy(Policy::Residue);
        assert_eq!(preparation.operations, Operations::not_run());
        assert!(preparation.awaiting_confirmation());

        preparation.record_policy(Policy::RestartRefused);
        assert!(preparation.awaiting_confirmation());
    }

    /// A residue in the setting is a failure of iteration 2 even when the
    /// policy is the one that changed. The cleanup stays owed, so the operator
    /// can try it again; a reset forgets everything.
    #[test]
    fn a_residue_fails_the_setting_and_stays_owed() {
        let mut preparation = Preparation::new();
        preparation.record_policy(Policy::Blocked);
        preparation.record_operations(Outcome::Failure, Outcome::Success);
        assert_eq!(preparation.operations.get(0), Outcome::Failure);
        assert_eq!(preparation.operations.get(1), Outcome::Success);
        assert!(preparation.awaiting_confirmation());

        let fresh = Preparation::new();
        assert_eq!(fresh.policy, Policy::Unread);
        assert_eq!(fresh.operations, Operations::not_run());
    }

    /// The two iterations are reported separately: one never stands in for
    /// the other.
    #[test]
    fn each_iteration_reports_its_own_outcome() {
        let operations = Operations {
            android_settings: Outcome::Success,
            install_policy: Outcome::Failure,
        };
        assert_eq!(operations.get(0), Outcome::Success);
        assert_eq!(operations.get(1), Outcome::Failure);
        assert_eq!(Operations::not_run().get(0), Outcome::Pending);
        assert_eq!(Operations::skipped().get(1), Outcome::Skipped);
    }
}

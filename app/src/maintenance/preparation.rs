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
//! Iterations 2 and 3 are one confirmed pass, and the pass is **one command**:
//! a single approval, one worker, one invocation of the script on the head
//! unit. That is what makes it atomic — a pass split over two commands could
//! be cut short between them, and the interruption would leave the setting
//! armed, which zygote replays at every start. A head unit that once came up
//! with a black screen and no ADB is why the cleanup is not a second call.
//!
//! What one command does not give is a rollback: the script writes, reads back
//! and reports, and the verdict is the read-back. A pass that left the setting
//! armed says so on the card instead of hiding it, and the run stops.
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
    /// A retry confirmed a refusal without authorizing other operations.
    BlockedReadOnly,
    /// The head unit answered something this program cannot read.
    Unconfirmed,
    /// The shell is not authorized, or the active user is not user 0.
    UserUnavailable,
}

impl Policy {
    /// Whether the two operations are owed: only a refusal asks for them.
    pub const fn owed(self) -> bool {
        matches!(self, Self::Blocked)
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
    pub const fn awaiting_confirmation(&self) -> bool {
        self.policy.owed()
            && !matches!(
                self.operations.install_policy,
                Outcome::Success | Outcome::Skipped
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a refusal owes the operator the two operations: an allowed policy
    /// skips them, and an unreadable one has said nothing yet.
    #[test]
    fn only_a_refusal_owes_the_two_operations() {
        assert!(Policy::Blocked.owed());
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
    }

    /// A residue in the setting is a failure of iteration 2 even when the
    /// policy is the one that changed, and a reset forgets everything.
    #[test]
    fn a_residue_fails_the_setting_and_a_reset_forgets_the_run() {
        let mut preparation = Preparation::new();
        preparation.record_policy(Policy::Blocked);
        preparation.record_operations(Outcome::Failure, Outcome::Success);
        assert_eq!(preparation.operations.get(0), Outcome::Failure);
        assert_eq!(preparation.operations.get(1), Outcome::Success);
        assert!(!preparation.awaiting_confirmation());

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

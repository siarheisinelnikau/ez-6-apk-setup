//! The maintenance workflow as data: the steps it shows, the outcome each
//! one can reach, and the rules for moving between them. Nothing here knows
//! about the head unit, the window, or the demo — it is the state machine
//! both of those drive, which is why the two can never disagree.
//!
//! What a step *is* lives beside it, in [`steps`]: one type per step, and the
//! contract they all answer to. What this module keeps is the order they run
//! in, the outcome each one is in, and the rules for moving between them.

#[cfg(test)]
mod tests;

pub mod preparation;
pub mod steps;

pub use preparation::{Policy, Preparation};
pub use steps::{Step, STEPS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Vin,
    Connection,
    AdbClient,
    Discovery,
    AdbReady,
    ApkRead,
    Inventory,
    /// The one step that changes the head unit: its check, the two operations
    /// its confirmation writes, and the framework restart that applies them.
    Preparation,
    Reconnect,
    InstallerVerify,
    Admission,
    Transfer,
    Install,
    AppCheck,
    Summary,
}

pub const VIN: usize = 0;
pub const USB_DEVICE: usize = 1;
pub const ADB_CLIENT: usize = 2;
pub const DISCOVERY: usize = 3;
pub const ADB_READY: usize = 4;
pub const APK_READ: usize = 5;
pub const INVENTORY: usize = 6;
pub const PREPARATION: usize = 7;
pub const RECONNECT: usize = 8;
pub const ADMISSION: usize = 10;
#[cfg(test)]
pub const TRANSFER: usize = 11;
pub const INSTALL: usize = 12;
pub const APP_CHECK: usize = 13;
pub const SUMMARY: usize = 14;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Pending,
    Success,
    AlreadyPresent,
    Skipped,
    Unavailable,
    Failure,
    Denied,
}

impl Outcome {
    pub fn succeeded(self) -> bool {
        matches!(self, Self::Success | Self::AlreadyPresent | Self::Skipped)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Progress {
    index: usize,
    outcomes: [Outcome; STEPS.len()],
    live: bool,
    redetect_target: bool,
}

impl Progress {
    pub fn live() -> Self {
        let mut progress = Self {
            live: true,
            ..Self::default()
        };
        progress.mark_unperformed_steps();
        progress
    }

    /// The step the workflow rests on.
    pub fn current_step(&self) -> Option<&'static dyn Step> {
        self.current().map(|index| STEPS[index])
    }

    /// Marks the stages a live installation never performs — they need the
    /// firmware installer API — while keeping the steps it does perform.
    fn mark_unperformed_steps(&mut self) {
        for (step, outcome) in self
            .outcomes
            .iter_mut()
            .enumerate()
            .take(APP_CHECK)
            .skip(PREPARATION)
        {
            if !STEPS[step].is_performed_live() {
                *outcome = Outcome::Unavailable;
            }
        }
    }

    /// Moves past the stages this run does not rest on: the ones a live
    /// installation cannot perform, and the ones already recorded as skipped.
    /// A step the run has nothing to do is still listed — it says «Skipped» —
    /// but it does not wait for a click.
    fn advance_past_stopped_steps(&mut self) {
        while self.index < STEPS.len() {
            let outcome = self.outcomes[self.index];
            if !matches!(outcome, Outcome::Unavailable | Outcome::Skipped) {
                break;
            }
            self.index += 1;
        }
    }

    pub fn current(self) -> Option<usize> {
        (self.index < STEPS.len()).then_some(self.index)
    }

    /// The shown step before the current one.
    pub fn previous(self) -> Option<usize> {
        self.shown()
            .into_iter()
            .take_while(|&step| step < self.index)
            .last()
    }

    /// The shown step after the current one.
    pub fn next(self) -> Option<usize> {
        self.shown().into_iter().find(|&step| step > self.index)
    }

    pub fn status(self, step: usize) -> Outcome {
        self.outcomes[step]
    }

    pub fn outcome(self) -> Outcome {
        self.current()
            .map_or(Outcome::Pending, |step| self.status(step))
    }

    pub fn kind(self) -> Option<StepKind> {
        self.current().map(|index| STEPS[index].kind())
    }

    /// Hidden stages are omitted from the live workflow.
    pub fn shown(self) -> Vec<usize> {
        (0..STEPS.len())
            .filter(|&step| self.outcomes[step] != Outcome::Unavailable)
            .collect()
    }

    /// The number a step is listed under, counting only the shown steps.
    pub fn number(self, step: usize) -> usize {
        self.shown()
            .iter()
            .position(|&shown| shown == step)
            .map_or(step + 1, |position| position + 1)
    }

    /// How far along the shown steps the run is.
    pub fn fraction(self) -> f32 {
        let shown = self.shown();
        let done = shown
            .iter()
            .filter(|&&step| self.status(step).succeeded())
            .count();
        done as f32 / shown.len().max(1) as f32
    }

    /// How many of the shown steps are done, for "Completed n/m".
    pub fn shown_completed(self) -> usize {
        self.shown()
            .into_iter()
            .filter(|&step| self.status(step).succeeded())
            .count()
    }

    pub fn sync_vin(&mut self, ready: bool) -> bool {
        if ready && self.current() == Some(VIN) {
            self.outcomes[VIN] = Outcome::Success;
            self.advance()
        } else if !ready && self.index > 0 {
            let adb_client = self.outcomes[ADB_CLIENT];
            *self = Self::live();
            self.outcomes[ADB_CLIENT] = adb_client;
            true
        } else {
            false
        }
    }

    pub fn record_adb_client(&mut self, available: bool) {
        self.outcomes[ADB_CLIENT] = if available {
            Outcome::Success
        } else {
            Outcome::Failure
        };
    }

    pub fn refresh_apk_check(&mut self, outcome: Outcome) -> bool {
        if self.current() != Some(APK_READ) {
            return false;
        }
        let changed = self.outcomes[APK_READ] != outcome;
        if changed {
            self.outcomes[APK_READ] = outcome;
        }
        changed
    }

    pub fn reset_files(&mut self) {
        if self.live && self.index >= APK_READ {
            self.index = APK_READ;
            self.outcomes[APK_READ..].fill(Outcome::Pending);
            self.redetect_target = false;
            self.mark_unperformed_steps();
        }
    }

    pub fn reset_target(&mut self) {
        if self.live && self.index >= DISCOVERY {
            self.index = DISCOVERY;
            self.outcomes[DISCOVERY..].fill(Outcome::Pending);
            self.redetect_target = false;
            self.mark_unperformed_steps();
        }
    }

    pub fn recheck_install_inventory(&mut self) {
        self.index = INVENTORY;
        self.outcomes[INVENTORY..].fill(Outcome::Pending);
        self.mark_unperformed_steps();
    }

    pub fn mark(&mut self, outcome: Outcome) -> bool {
        let Some(step) = self.current() else {
            return false;
        };
        if self.outcome() != Outcome::Pending
            || matches!(
                outcome,
                Outcome::Pending | Outcome::Skipped | Outcome::Unavailable
            )
        {
            return false;
        }
        let kind = STEPS[step].kind();
        match outcome {
            Outcome::Denied if kind != StepKind::Admission => return false,
            Outcome::AlreadyPresent
                if !matches!(kind, StepKind::Inventory | StepKind::Preparation) =>
            {
                return false
            }
            _ => {}
        }
        self.outcomes[step] = outcome;
        true
    }

    /// Records the verdict of a step that already answered. The preparation
    /// keeps its check's failure while its confirmed pass runs, and the fact
    /// on the car afterwards is what the step says.
    pub fn settle(&mut self, outcome: Outcome) -> bool {
        let Some(step) = self.current() else {
            return false;
        };
        if self.outcomes[step] == outcome {
            return false;
        }
        self.outcomes[step] = outcome;
        true
    }

    pub fn retry_start(self) -> Option<usize> {
        let step = self.current()?;
        if self.status(step) != Outcome::Failure {
            return None;
        }
        if self.live && self.redetect_target && step >= DISCOVERY {
            return Some(DISCOVERY);
        }
        let current = STEPS[step];
        Some(match current.kind() {
            StepKind::Reconnect | StepKind::InstallerVerify => RECONNECT,
            StepKind::Admission | StepKind::Transfer | StepKind::Install => INVENTORY,
            StepKind::AppCheck if !self.live => INVENTORY,
            _ if current.reads_the_head_unit() => USB_DEVICE,
            // The preparation retries its own check: the confirmation is only
            // worth offering again once the policy is known.
            _ => step,
        })
    }

    pub fn rediscover_on_retry(&mut self) {
        self.redetect_target = true;
    }

    /// Moves the workflow back to the preparation card without changing the
    /// outcomes already recorded. Used by the restart-only button when the
    /// operator inspects the clean preparation from another step.
    pub fn focus_preparation(&mut self) {
        self.index = PREPARATION;
    }

    /// A framework restart can drop USB and change the ADB transport. The
    /// recovery step has to be walked again even if an earlier check had
    /// marked it successful.
    pub fn await_reconnect(&mut self) {
        self.outcomes[RECONNECT] = Outcome::Pending;
        self.index = RECONNECT;
        self.redetect_target = false;
    }

    pub fn retry(&mut self) -> bool {
        let Some(start) = self.retry_start() else {
            return false;
        };
        self.outcomes[start..=self.index].fill(Outcome::Pending);
        if self.live {
            self.mark_unperformed_steps();
        }
        self.index = start;
        self.redetect_target = false;
        true
    }

    pub fn review_packages_after_denial(&mut self) -> bool {
        if self.outcome() != Outcome::Denied {
            return false;
        }
        self.outcomes[APK_READ..].fill(Outcome::Pending);
        if self.live {
            self.mark_unperformed_steps();
        }
        self.index = APK_READ;
        true
    }

    pub fn advance(&mut self) -> bool {
        let outcome = self.outcome();
        if !outcome.succeeded() && outcome != Outcome::Unavailable {
            return false;
        }
        match outcome {
            Outcome::AlreadyPresent if self.index == INVENTORY => {
                // The stages a live run never performs stay what they are:
                // marking them skipped would list them again.
                for outcome in &mut self.outcomes[PREPARATION..=APP_CHECK] {
                    if *outcome != Outcome::Unavailable {
                        *outcome = Outcome::Skipped;
                    }
                }
                self.index = SUMMARY;
            }
            Outcome::AlreadyPresent => {
                for outcome in &mut self.outcomes[self.index + 1..ADMISSION] {
                    if *outcome != Outcome::Unavailable {
                        *outcome = Outcome::Skipped;
                    }
                }
                self.index = ADMISSION;
                self.advance_past_stopped_steps();
            }
            _ => {
                self.index += 1;
                self.advance_past_stopped_steps();
            }
        }
        true
    }

    pub fn show_summary(&mut self) -> bool {
        if !self.live || !(INVENTORY..SUMMARY).contains(&self.index) {
            return false;
        }
        self.index = SUMMARY;
        self.outcomes[SUMMARY] = Outcome::Success;
        true
    }
}

//! What drives the maintenance workflow, and how this run of the app was
//! started.
//!
//! A live run marks a step once the head unit has answered it; the demo marks
//! it when the operator says what happened. Each of them owns its own copy of
//! the step list, so rehearsing a run can never move a real one along, and the
//! window asks the mode what a click means instead of branching on a flag the
//! workflow would have to respect anyway.

use super::*;

/// A run against the head unit: the workflow waits for ADB.
pub(super) struct Live {
    progress: Progress,
}

/// The rehearsal: the operator decides the outcome of every step.
pub(super) struct Demo {
    progress: Progress,
}

/// Which of the two the progress dialog is showing.
pub(super) enum Mode {
    Live(Live),
    Demo(Demo),
}

impl Mode {
    pub(super) fn live() -> Self {
        Self::live_with(false, false)
    }

    /// A live run that knows what the window already knows: the VIN is only
    /// the first step once all four digits are there, and an adb on disk is
    /// one that has already been found.
    pub(super) fn live_with(vin_ready: bool, adb_available: bool) -> Self {
        let mut progress = Progress::live();
        progress.sync_vin(vin_ready);
        if adb_available {
            progress.record_adb_client(true);
        }
        Self::Live(Live { progress })
    }

    pub(super) fn demo() -> Self {
        Self::Demo(Demo {
            progress: Progress::default(),
        })
    }

    /// The demo of a particular run of the workflow, for the screenshots.
    pub(super) fn showing_demo(progress: Progress) -> Self {
        Self::Demo(Demo { progress })
    }

    /// Whether the step list on screen is the one the head unit drives.
    pub(super) fn is_live(&self) -> bool {
        matches!(self, Self::Live(_))
    }

    pub(super) fn progress(&self) -> Progress {
        match self {
            Self::Live(run) => run.progress,
            Self::Demo(run) => run.progress,
        }
    }

    pub(super) fn progress_mut(&mut self) -> &mut Progress {
        match self {
            Self::Live(run) => &mut run.progress,
            Self::Demo(run) => &mut run.progress,
        }
    }

    /// Debug builds let the operator switch the dialog to the other list. The
    /// run that comes back is a fresh one: the demo answers for a head unit
    /// that was never asked, so its answers are not carried over.
    #[cfg(debug_assertions)]
    pub(super) fn toggled(&self, vin_ready: bool, adb_available: bool) -> Self {
        if self.is_live() {
            Self::demo()
        } else {
            Self::live_with(vin_ready, adb_available)
        }
    }

    /// Only a live run has a head unit to ask. The demo waits for the
    /// operator, so nothing is started when a step comes up.
    pub(super) fn polls_the_head_unit(&self) -> bool {
        self.is_live()
    }

    /// Only a live run can send the operator back to the VIN field or the APK
    /// list, because only it reads anything from there.
    pub(super) fn offers_navigation(&self) -> bool {
        self.is_live()
    }

    /// A result from the head unit may only move the list it was asked for.
    /// Switching to the demo while a command is still running leaves the
    /// answer with nowhere to go.
    pub(super) fn accepts_head_unit_results(&self) -> bool {
        self.is_live()
    }

    /// The four VIN digits decide whether the first step of a live run is
    /// already behind the operator. The demo answers for itself.
    pub(super) fn sync_vin(&mut self, ready: bool) -> bool {
        match self {
            Self::Live(run) => run.progress.sync_vin(ready),
            Self::Demo(_) => false,
        }
    }

    /// Reading the selected APKs settles the file step of a live run.
    pub(super) fn refresh_apk_check(&mut self, outcome: Outcome) -> bool {
        match self {
            Self::Live(run) => run.progress.refresh_apk_check(outcome),
            Self::Demo(_) => false,
        }
    }

    /// The operator said what happened at the current step. Returns the step
    /// whose outcome actually changed, which is what the log reports.
    pub(super) fn choose(&mut self, outcome: Outcome) -> Option<usize> {
        match self {
            Self::Live(_) => None,
            Self::Demo(run) => {
                let changed = run.progress.mark(outcome);
                changed.then(|| run.progress.current()).flatten()
            }
        }
    }

    /// Jumping to the summary leaves the remaining steps of a live run
    /// unrun; the demo has the operator walk them.
    pub(super) fn show_summary(&mut self) -> bool {
        match self {
            Self::Live(run) => run.progress.show_summary(),
            Self::Demo(_) => false,
        }
    }

    /// Start the workflow over from the first step.
    pub(super) fn restart(&mut self, vin_ready: bool, adb_available: bool) {
        match self {
            Self::Live(run) => {
                let mut progress = Progress::live();
                progress.sync_vin(vin_ready);
                if adb_available {
                    progress.record_adb_client(true);
                }
                run.progress = progress;
            }
            Self::Demo(demo) => demo.progress = Progress::default(),
        }
    }

    /// What the command log puts in front of a step the operator decided, so
    /// a rehearsal is never mistaken for a command the head unit answered.
    pub(super) fn caption(&self) -> Option<crate::maintenance::steps::Text> {
        match self {
            Self::Live(_) => None,
            Self::Demo(_) => Some(crate::maintenance::steps::text("Demo", "Демо")),
        }
    }
}

/// How this run of the app was started. `--demo` starts it with no head unit
/// behind the window at all: the maintenance demo is the whole application.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Launch {
    HeadUnit,
    Demo,
}

impl Launch {
    /// Whether the workspace is behind the dialog to go back to.
    pub(super) fn returns_home(self) -> bool {
        self == Self::HeadUnit
    }

    /// Whether the packages on the head unit can be listed and removed.
    pub(super) fn scans_installed_packages(self) -> bool {
        self == Self::HeadUnit
    }

    /// Debug builds offer to switch a real run over to the demo.
    #[cfg(debug_assertions)]
    pub(super) fn offers_the_demo_toggle(self) -> bool {
        self == Self::HeadUnit
    }

    /// What the log says once the window has been drawn for the first time.
    pub(super) fn greeting(self) -> (&'static str, &'static str) {
        match self {
            Self::HeadUnit => ("< Interface ready.", "< Интерфейс готов."),
            Self::Demo => ("< Demo ready.", "< Демо готово."),
        }
    }

    /// Closing the dialog ends a demo run: there is nothing left to show.
    pub(super) fn closes_when_the_dialog_closes(self) -> bool {
        self == Self::Demo
    }
}

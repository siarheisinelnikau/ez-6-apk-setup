//! What the maintenance workflow is busy with: which step list is
//! showing, which head unit job is running, and how the window animates.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialog {
    Progress,
}

pub(super) enum Motion {
    Splash,
    StartupReveal,
    Page,
    Entrance,
    Step { from: f32 },
}

impl Motion {
    pub(super) fn duration(&self) -> Duration {
        match self {
            Self::Splash => SPLASH_ENTRANCE_DURATION,
            Self::StartupReveal => STARTUP_REVEAL_DURATION,
            Self::Page => PAGE_DURATION,
            Self::Entrance | Self::Step { .. } => MOTION_DURATION,
        }
    }
}

pub(super) struct Animation {
    pub(super) motion: Motion,
    pub(super) start: Instant,
}

pub(super) struct StartupReveal {
    pub(super) scene: Surface,
    pub(super) workspace: Surface,
}

pub(super) enum ClipboardWrite {
    Copied,
    Busy,
    Failed,
}

pub(super) struct PendingLogCopy {
    pub(super) text: String,
    pub(super) retries: u8,
}

/// What the maintenance workflow is on: the mode that drives it, and the
/// head unit jobs a live run has in flight.
pub(super) struct Maintenance {
    pub(super) mode: Mode,
    pub(super) adb: Option<AdbCheck>,
    pub(super) target_serial: Option<String>,
    pub(super) package_request: Option<PackageRequest>,
    /// A check was asked for while a cancelled one was still letting go of
    /// the head unit; it starts once that one has answered.
    pub(super) package_recheck: bool,
    pub(super) package_report: Option<PackageReport>,
    pub(super) install: Option<PackageRequest>,
    pub(super) install_transport: Option<u64>,
    pub(super) install_block: Option<crate::model::InstallBlock>,
    /// What the two operations of the preparation ended as, for the card that
    /// names them. `Pending` in both is "not confirmed yet".
    pub(super) preparation: crate::maintenance::Preparation,
}

impl Default for Maintenance {
    fn default() -> Self {
        Self {
            mode: Mode::live(),
            adb: None,
            target_serial: None,
            package_request: None,
            package_recheck: false,
            package_report: None,
            install: None,
            install_transport: None,
            install_block: None,
            preparation: crate::maintenance::Preparation::default(),
        }
    }
}

impl Maintenance {
    /// The step list the progress dialog is showing.
    pub(super) fn steps(&self) -> Progress {
        self.mode.progress()
    }

    pub(super) fn steps_mut(&mut self) -> &mut Progress {
        self.mode.progress_mut()
    }
}

pub(super) struct PackageRequest {
    pub(super) id: u64,
    pub(super) step: usize,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) policy_attempt: Option<u8>,
    /// The one confirmed pass of the preparation: one button, one worker, and
    /// a window that takes no clicks until the head unit has answered it.
    /// A read-only check is not this — the operator may cancel or look away
    /// from one, and the pass holds the window.
    pub(super) confirmed: bool,
}

impl PackageRequest {
    pub(super) fn new(id: u64, step: usize) -> Self {
        Self {
            id,
            step,
            cancelled: Arc::new(AtomicBool::new(false)),
            policy_attempt: None,
            confirmed: false,
        }
    }
}

pub(super) enum AdbCheck {
    Checking {
        step: usize,
        deadline: Instant,
        last: Option<Device>,
    },
    Checked {
        step: usize,
        device: Device,
    },
    Cancelled,
}

#[derive(Default)]
pub(super) struct RenderStats {
    pub(super) frames: u32,
    pub(super) presents: u32,
    pub(super) splash_presents: u32,
    pub(super) reveal_presents: u32,
    pub(super) reveal_frames: u32,
    pub(super) reveal_raster_time: Duration,
    pub(super) raster_time: Duration,
    pub(super) present_time: Duration,
    pub(super) motion_ticks: u32,
}

pub(super) struct RenderDiagnostic {
    pub(super) path: PathBuf,
    pub(super) phase: usize,
    pub(super) stats: RenderStats,
    pub(super) splash_visible_for: Duration,
    pub(super) reveal_prepare_time: Duration,
    pub(super) samples: Vec<serde_json::Value>,
}

impl RenderDiagnostic {
    pub(super) fn finish(self, error: Option<&str>) {
        let report = serde_json::json!({
            "backend": "GDI and GDI+ on a 32-bit DIB; BitBlt to the window",
            "pid": std::process::id(),
            "splash_visible_ms": self.splash_visible_for.as_secs_f64() * 1000.,
            "reveal_prepare_ms": self.reveal_prepare_time.as_secs_f64() * 1000.,
            "samples": self.samples,
            "error": error,
        });
        let result = std::fs::write(self.path, report.to_string());
        unsafe { PostQuitMessage(i32::from(error.is_some() || result.is_err())) };
    }
}

#[derive(Clone)]
pub(super) struct Events {
    pub(super) sender: Sender<Event>,
    pub(super) window: usize,
}

impl Events {
    pub(super) fn log(&self, entry: String) {
        self.send(Event::Log(entry));
    }

    pub(super) fn send(&self, event: Event) {
        if self.sender.send(event).is_ok() {
            unsafe { PostMessageW(self.window as HWND, WAKE, 0, 0) };
        }
    }

    /// Runs `work` on a thread of its own and sends the event it returns.
    ///
    /// The window clears its "busy" state — a scan, an installation stage, a
    /// removal — only when that event arrives, and refuses to close while an
    /// installation is busy. A worker that panicked and never answered would
    /// leave the window waiting for good, with nothing in the log to say why.
    /// So a panic, or a thread that could not be started, is turned into the
    /// event `failed` builds from its message, after the message is logged.
    pub(super) fn spawn(
        &self,
        work: impl FnOnce(&Events) -> Event + Send + 'static,
        failed: impl Fn(String) -> Event + Clone + Send + 'static,
    ) {
        let events = self.clone();
        let fallback = failed.clone();
        let started = std::thread::Builder::new().spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&events)));
            let event = outcome.unwrap_or_else(|panic| {
                let message = panic_message(panic.as_ref());
                events.log(format!("< Internal error: {message}"));
                failed(message)
            });
            events.send(event);
        });
        if let Err(error) = started {
            let message = format!("Could not start a worker thread: {error}");
            self.log(format!("< {message}"));
            self.send(fallback(message));
        }
    }
}

/// What a panic said, when it said it as text.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a worker thread stopped unexpectedly".to_owned())
}

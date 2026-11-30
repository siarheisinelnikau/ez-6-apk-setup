//! What the maintenance workflow is busy with: which step list is
//! showing, which head unit job is running, and how the window animates.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialog {
    Progress,
    Code,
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
            Self::Splash => SPLASH_DURATION,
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

pub(super) struct Maintenance {
    pub(super) live: Progress,
    pub(super) demo: Progress,
    pub(super) simulation: bool,
    pub(super) adb: Option<AdbCheck>,
    pub(super) target_serial: Option<String>,
    pub(super) package_request: Option<PackageRequest>,
    pub(super) package_report: Option<PackageReport>,
    pub(super) install: Option<PackageRequest>,
}

impl Default for Maintenance {
    fn default() -> Self {
        Self {
            live: Progress::live(),
            demo: Progress::default(),
            simulation: false,
            adb: None,
            target_serial: None,
            package_request: None,
            package_report: None,
            install: None,
        }
    }
}

impl Maintenance {
    pub(super) fn state(&self) -> Progress {
        if self.simulation {
            self.demo
        } else {
            self.live
        }
    }

    pub(super) fn state_mut(&mut self) -> &mut Progress {
        if self.simulation {
            &mut self.demo
        } else {
            &mut self.live
        }
    }
}

pub(super) struct PackageRequest {
    pub(super) id: u64,
    pub(super) step: usize,
    pub(super) cancelled: Arc<AtomicBool>,
}

impl PackageRequest {
    pub(super) fn new(id: u64, step: usize) -> Self {
        Self {
            id,
            step,
            cancelled: Arc::new(AtomicBool::new(false)),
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
}

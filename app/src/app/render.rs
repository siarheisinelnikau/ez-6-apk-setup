//! Drawing, the splash, and the motion that drives the animations.

use super::*;

impl App {
    pub(super) fn paint(&mut self) {
        let mut presented_splash = false;
        let mut presented_workspace = false;
        // SAFETY: BeginPaint and EndPaint are paired on every path that gets a
        // device context, and nothing draws with it after EndPaint.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(self.window, &mut paint);
            if !dc.is_null()
                && IsWindowVisible(self.window) != 0
                && IsIconic(self.window) == 0
                && self.render_client()
            {
                if let Some(surface) = &self.surface {
                    let start = self.diagnostic.as_ref().map(|_| Instant::now());
                    let presented = surface.blit(dc);
                    presented_splash = presented && self.startup;
                    presented_workspace =
                        presented && !self.startup && self.startup_reveal.is_none();
                    if let (Some(diagnostic), Some(start)) = (&mut self.diagnostic, start) {
                        diagnostic.stats.presents += u32::from(presented);
                        diagnostic.stats.splash_presents += u32::from(presented_splash);
                        diagnostic.stats.reveal_presents +=
                            u32::from(presented && self.startup_reveal.is_some());
                        diagnostic.stats.present_time += start.elapsed();
                    }
                }
            }
            EndPaint(self.window, &paint);
        }
        if presented_splash && self.splash_first_presented_at.is_none() {
            self.begin_splash();
        }
        if presented_workspace {
            self.confirm_update_restart();
        }
    }

    pub(super) fn render_client(&mut self) -> bool {
        let mut rectangle = RECT::default();
        if unsafe { GetClientRect(self.window, &mut rectangle) } == 0 {
            return false;
        }
        self.render_surface(rectangle.right, rectangle.bottom, None)
    }

    pub(super) fn render_surface(&mut self, width: i32, height: i32, sample: Option<f32>) -> bool {
        if width <= 0 || height <= 0 {
            return false;
        }
        if self
            .surface
            .as_ref()
            .is_none_or(|surface| surface.width != width || surface.height != height)
        {
            if self.startup_reveal.is_some() {
                self.stop_motion();
            }
            // Without a surface there is nothing to draw into; the next paint
            // asks again, and the window simply waits for one that works.
            self.surface = Surface::new(width, height).ok();
            if self.startup && self.startup_art.is_none() {
                match StartupArt::load() {
                    Ok(art) => self.startup_art = Some(art),
                    Err(error) => self.log(format!("Startup artwork: {error:#}")),
                }
            }
            if self.brand_icon.is_none() {
                self.brand_icon = BrandIcon::load();
            }
            self.dirty = true;
        }
        let Some(surface) = &mut self.surface else {
            return false;
        };
        if self.dirty {
            let start = self.diagnostic.as_ref().map(|_| Instant::now());
            if let Some(reveal) = &self.startup_reveal {
                let progress = sample.unwrap_or_else(|| {
                    self.animation.as_ref().map_or(1., |animation| {
                        animation.start.elapsed().as_secs_f32()
                            / STARTUP_REVEAL_DURATION.as_secs_f32()
                    })
                });
                surface.dissolve(
                    &reveal.scene,
                    &reveal.workspace,
                    ui::window_background(self.settings.theme),
                    progress,
                );
            } else {
                let Ok(mut canvas) = Canvas::open(surface.dc, self.scale) else {
                    return false;
                };
                let mut view = self.view();
                if let Some(sample) = sample {
                    view.motion.scene = sample.clamp(0., 1.);
                }
                self.hits = ui::render(&mut canvas, &view);
            }
            if let (Some(diagnostic), Some(start)) = (&mut self.diagnostic, start) {
                let elapsed = start.elapsed();
                diagnostic.stats.frames += 1;
                diagnostic.stats.raster_time += elapsed;
                if self.startup_reveal.is_some() {
                    diagnostic.stats.reveal_frames += 1;
                    diagnostic.stats.reveal_raster_time += elapsed;
                }
            }
            self.dirty = false;
        }
        true
    }

    pub(super) fn sample_render(&mut self) {
        let Some(mut run) = self.diagnostic.take() else {
            return;
        };
        let stage = [
            "startup",
            "visible_idle",
            "open_progress",
            "step_animation",
            "dialog_idle",
            "hidden",
            "restore",
            "restored_idle",
        ];
        let stats = std::mem::take(&mut run.stats);
        run.samples.push(serde_json::json!({
            "stage": stage[run.phase],
            "visible": unsafe { IsWindowVisible(self.window) != 0 },
            "frames": stats.frames,
            "presents": stats.presents,
            "splash_presents": stats.splash_presents,
            "reveal_presents": stats.reveal_presents,
            "reveal_frames": stats.reveal_frames,
            "reveal_raster_ms": stats.reveal_raster_time.as_secs_f64() * 1000.,
            "raster_ms": stats.raster_time.as_secs_f64() * 1000.,
            "present_ms": stats.present_time.as_secs_f64() * 1000.,
            "motion_ticks": stats.motion_ticks,
        }));
        let next_ms = match run.phase {
            0 => 5_000,
            1 => {
                self.maintenance.mode = Mode::demo();
                self.open_dialog(Dialog::Progress);
                1_350
            }
            2 => {
                self.perform(Action::ProgressResult(Outcome::Success));
                1_350
            }
            3 => 5_000,
            4 => {
                self.perform(Action::ProgressNext);
                unsafe { ShowWindow(self.window, SW_HIDE) };
                self.stop_motion();
                self.perform(Action::ProgressResult(Outcome::Failure));
                5_000
            }
            5 => {
                unsafe { ShowWindow(self.window, SW_SHOWNOACTIVATE) };
                self.mark_dirty();
                750
            }
            6 => 5_000,
            _ => {
                run.finish(None);
                return;
            }
        };
        run.phase += 1;
        self.diagnostic = Some(run);
        self.schedule_render_sample(next_ms);
    }

    pub(super) fn schedule_render_sample(&mut self, delay_ms: u32) {
        if unsafe { SetTimer(self.window, RENDER_TIMER, delay_ms, None) } == 0 {
            if let Some(run) = self.diagnostic.take() {
                run.finish(Some("Could not schedule the next render sample"));
            }
        }
    }

    pub(super) fn begin_splash(&mut self) {
        self.splash_first_presented_at = Some(Instant::now());
        unsafe { KillTimer(self.window, SPLASH_WATCHDOG_TIMER) };
        let duration = if self.animate {
            SPLASH_DURATION
        } else {
            STATIC_SPLASH_DURATION
        };
        if unsafe { SetTimer(self.window, SPLASH_TIMER, duration.as_millis() as u32, None) } == 0 {
            self.finish_splash();
        } else if self.animate {
            self.start_motion(Motion::Splash);
        }
    }

    pub(super) fn finish_splash(&mut self) {
        if !self.startup {
            return;
        }
        if !self.window.is_null() {
            unsafe {
                KillTimer(self.window, SPLASH_TIMER);
                KillTimer(self.window, SPLASH_WATCHDOG_TIMER);
            }
        }
        self.stop_motion();
        self.startup = false;
        self.startup_art = None;
        let first_present = self.splash_first_presented_at.take();
        if let Some(mut diagnostic) = self.diagnostic.take() {
            let Some(first_present) = first_present else {
                diagnostic.finish(Some("The startup window did not present a splash frame"));
                return;
            };
            diagnostic.splash_visible_for = first_present.elapsed();
            self.diagnostic = Some(diagnostic);
            self.schedule_render_sample(650);
        } else if first_present.is_none() {
            self.log_text(
                "< Startup splash could not be displayed.",
                "< Не удалось отобразить заставку.",
            );
        } else {
            let (en, ru) = self.launch.greeting();
            self.log_text(en, ru);
        }
        if self.animate && self.visible() && first_present.is_some() {
            let start = self.diagnostic.as_ref().map(|_| Instant::now());
            let result = self.prepare_startup_reveal();
            if let (Some(diagnostic), Some(start)) = (&mut self.diagnostic, start) {
                diagnostic.reveal_prepare_time = start.elapsed();
            }
            match result {
                Ok(()) => {
                    self.start_motion(Motion::StartupReveal);
                    return;
                }
                Err(error) => self.log(format!("Startup transition: {error:#}")),
            }
        }
        let motion = if self.dialog == Some(Dialog::Progress) {
            Motion::Entrance
        } else {
            Motion::Page
        };
        self.start_motion(motion);
    }

    pub(super) fn prepare_startup_reveal(&mut self) -> Result<()> {
        // Keep the last presented frame and render the destination only once for the dissolve.
        let scene = self.surface.take().context("Missing night scene")?;
        let workspace = Surface::new(scene.width, scene.height)?;
        let output = Surface::new(scene.width, scene.height)?;
        {
            let mut canvas = Canvas::open(workspace.dc, self.scale)?;
            let mut view = self.view();
            if self.dialog == Some(Dialog::Progress) {
                view.motion.scene = 0.;
                view.motion.emphasis = 0.;
            }
            ui::render(&mut canvas, &view);
        }
        self.surface = Some(output);
        self.startup_reveal = Some(StartupReveal { scene, workspace });
        self.dirty = true;
        Ok(())
    }

    pub(super) fn start_motion(&mut self, motion: Motion) {
        if !matches!(motion, Motion::StartupReveal) {
            self.startup_reveal = None;
        }
        let interval = if matches!(
            motion,
            Motion::Splash | Motion::StartupReveal | Motion::Page
        ) {
            16
        } else {
            32
        };
        let tick = self.animate
            && self.visible()
            && unsafe { SetTimer(self.window, MOTION_TIMER, interval, None) } != 0;
        if tick {
            self.animation = Some(Animation {
                motion,
                start: Instant::now(),
            });
        } else {
            self.stop_motion();
        }
        self.mark_dirty();
    }

    pub(super) fn stop_motion(&mut self) {
        self.startup_reveal = None;
        if self.animation.take().is_some() {
            unsafe { KillTimer(self.window, MOTION_TIMER) };
            self.dirty = true;
        }
    }

    pub(super) fn tick_motion(&mut self) {
        let Some(animation) = &self.animation else {
            return;
        };
        if let Some(diagnostic) = &mut self.diagnostic {
            diagnostic.stats.motion_ticks += 1;
        }
        if !self.visible() {
            self.stop_motion();
            return;
        }
        if animation.start.elapsed() >= animation.motion.duration() {
            let play_step = matches!(animation.motion, Motion::StartupReveal)
                && self.dialog == Some(Dialog::Progress);
            self.stop_motion();
            if play_step {
                self.start_motion(Motion::Step {
                    from: self.maintenance.steps().fraction(),
                });
                return;
            }
        }
        self.mark_dirty();
    }

    pub(super) fn motion_frame(&self) -> ModalFrame {
        let mut frame = ModalFrame {
            entrance: 1.,
            emphasis: 1.,
            completion: self.maintenance.steps().fraction(),
            scene: 1.,
        };
        if self.startup {
            if self.animate {
                frame.scene = self.splash_first_presented_at.map_or(0., |start| {
                    if self
                        .animation
                        .as_ref()
                        .is_some_and(|animation| matches!(animation.motion, Motion::Splash))
                    {
                        (start.elapsed().as_secs_f32() / SPLASH_DURATION.as_secs_f32()).min(1.)
                    } else {
                        1.
                    }
                });
            }
            return frame;
        }
        if let Some(animation) = &self.animation {
            let elapsed = animation.start.elapsed().as_secs_f32();
            let eased = 1. - (1. - (elapsed / 0.50).clamp(0., 1.)).powi(3);
            frame.emphasis = eased;
            if !matches!(animation.motion, Motion::Page) {
                frame.scene = (elapsed / animation.motion.duration().as_secs_f32()).min(1.);
            }
            match animation.motion {
                Motion::Splash | Motion::StartupReveal => {}
                Motion::Page | Motion::Entrance => {
                    frame.entrance = 1. - (1. - (elapsed / 0.24).clamp(0., 1.)).powi(3)
                }
                Motion::Step { from } => {
                    frame.completion = from + eased * (frame.completion - from)
                }
            }
        }
        frame
    }
}

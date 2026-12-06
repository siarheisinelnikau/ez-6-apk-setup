//! Win32 message dispatch for the main window.

use super::*;

impl App {
    pub(super) fn message(
        &mut self,
        hwnd: HWND,
        message: u32,
        w: WPARAM,
        l: LPARAM,
    ) -> Option<LRESULT> {
        let handled = match message {
            WM_PAINT => {
                self.paint();
                true
            }
            WM_CLOSE => {
                self.close();
                true
            }
            WAKE => {
                self.receive();
                true
            }
            WM_TIMER => {
                match w {
                    CLOCK_TIMER => self.tick_clock(),
                    SAVE_TIMER => self.persist(),
                    RENDER_TIMER => self.sample_render(),
                    MOTION_TIMER => self.tick_motion(),
                    ADB_POLL_TIMER => self.tick_adb_check(),
                    SPLASH_TIMER => self.finish_splash(),
                    SPLASH_WATCHDOG_TIMER if self.splash_first_presented_at.is_none() => {
                        self.finish_splash();
                    }
                    PIN_COPY_TIMER => {
                        unsafe { KillTimer(self.window, PIN_COPY_TIMER) };
                        if self.copied_pin.take().is_some() {
                            self.mark_dirty();
                        }
                    }
                    LOG_COPY_TIMER => {
                        unsafe { KillTimer(self.window, LOG_COPY_TIMER) };
                        if self.pending_log_copy.is_some() {
                            self.try_copy_logs(write_clipboard_text);
                        } else if self.log_copy_feedback.take().is_some() {
                            self.mark_dirty();
                        }
                    }
                    _ => {}
                }
                true
            }
            WM_NCHITTEST => {
                let (x, y) = self.cursor(hwnd, l);
                let top = if self.startup { 70. } else { ui::WORKSPACE_TOP };
                if self.at(x, y).is_none() && (y < top || ui::WINDOW_GRIP.contains(x, y)) {
                    return Some(HTCAPTION as LRESULT);
                }
                false
            }
            WM_SIZE => {
                if w as u32 == SIZE_MINIMIZED || self.startup_reveal.is_some() {
                    self.stop_motion();
                }
                self.surface = None;
                self.mark_dirty();
                true
            }
            WM_SHOWWINDOW if w == 0 => {
                self.stop_motion();
                false
            }
            WM_SETTINGCHANGE => {
                self.animate = animations_enabled();
                if !self.animate && self.animation.is_some() {
                    self.stop_motion();
                    self.mark_dirty();
                }
                false
            }
            WM_DPICHANGED => {
                if self.startup_reveal.is_some() {
                    self.stop_motion();
                }
                self.place(l as *const RECT);
                self.mark_dirty();
                true
            }
            // The timed diagnostic drives its own controls. User input would
            // introduce unrelated animations into the idle samples.
            WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL
            | WM_KEYDOWN | WM_CHAR
                if self.diagnostic.is_some() =>
            {
                true
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.logical(l);
                self.move_pointer_drag(x, y);
                let hot = self.at(x, y).map(|hit| hit.action);
                if self.hot != hot {
                    self.hot = hot;
                    self.mark_dirty();
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        TrackMouseEvent(&mut tracking);
                    }
                }
                true
            }
            WM_MOUSELEAVE => {
                if self.hot.take().is_some() {
                    self.mark_dirty();
                }
                true
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.logical(l);
                self.press_at(hwnd, x, y);
                true
            }
            WM_LBUTTONUP => {
                let (x, y) = self.logical(l);
                let pressed = self.pressed.take();
                let action = self.at(x, y).map(|hit| hit.action);
                self.end_pointer_drag(true);
                if pressed.is_some() {
                    unsafe { ReleaseCapture() };
                    self.mark_dirty();
                }
                if let Some(action) = action.filter(|action| Some(*action) == pressed) {
                    self.perform(action);
                }
                true
            }
            WM_CANCELMODE => {
                self.end_pointer_drag(true);
                if self.pressed.take().is_some() {
                    unsafe { ReleaseCapture() };
                    self.mark_dirty();
                }
                true
            }
            WM_CAPTURECHANGED => {
                if self.pressed.take().is_some() {
                    self.mark_dirty();
                }
                self.end_pointer_drag(false);
                true
            }
            WM_MOUSEWHEEL => {
                let (x, y) = self.cursor(hwnd, l);
                self.scroll_wheel(x, y, (w >> 16) as u16 as i16 as i32);
                true
            }
            WM_KEYDOWN => self.key(w as u16),
            WM_CHAR => self.utf16_char(w as u16),
            _ => false,
        };
        handled.then_some(0)
    }
}

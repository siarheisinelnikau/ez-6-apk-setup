//! Pointer, keyboard, and window placement: input in, actions out.

use super::*;

impl App {
    pub(super) fn place(&mut self, suggested: *const RECT) {
        unsafe {
            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor);
            let monitor = if suggested.is_null() {
                MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromRect(suggested, MONITOR_DEFAULTTONEAREST)
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return;
            }
            let work = info.rcWork;
            let mut dpi_x = 96_u32;
            let mut dpi_y = 96_u32;
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) != 0 {
                dpi_x = GetDpiForWindow(self.window).max(96);
            }
            let width = work.right - work.left;
            let height = work.bottom - work.top;
            let scale = (dpi_x as f32 / 96.)
                .min((width - 20) as f32 / ui::WIDTH as f32)
                .min((height - 20) as f32 / ui::HEIGHT as f32)
                .max(0.55);
            if (self.scale - scale).abs() > 0.002 {
                self.scale = scale;
                self.surface = None;
            }
            let pixel_width = self.pixel(ui::WIDTH as f32).min(width);
            let pixel_height = self.pixel(ui::HEIGHT as f32).min(height);
            let (x, y) = if let Some(suggested) = suggested.as_ref() {
                (
                    suggested.left.clamp(work.left, work.right - pixel_width),
                    suggested.top.clamp(work.top, work.bottom - pixel_height),
                )
            } else {
                (
                    work.left + (width - pixel_width) / 2,
                    work.top + (height - pixel_height) / 2,
                )
            };
            SetWindowPos(
                self.window,
                null_mut(),
                x,
                y,
                pixel_width,
                pixel_height,
                SWP_NOACTIVATE | SWP_NOCOPYBITS,
            );
        }
    }

    pub(super) fn pixel(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    /// Cursor coordinates in logical units. Windows already sends client
    /// coordinates for mouse messages, so no second conversion is needed.
    pub(super) fn logical(&self, value: LPARAM) -> (f32, f32) {
        (
            (value as u16 as i16) as f32 / self.scale,
            ((value >> 16) as u16 as i16) as f32 / self.scale,
        )
    }

    /// Screen coordinates, as WM_NCHITTEST receives them.
    pub(super) fn cursor(&self, hwnd: HWND, l: LPARAM) -> (f32, f32) {
        unsafe {
            let mut point = POINT {
                x: (l as u16 as i16) as i32,
                y: ((l >> 16) as u16 as i16) as i32,
            };
            ScreenToClient(hwnd, &mut point);
            (point.x as f32 / self.scale, point.y as f32 / self.scale)
        }
    }

    pub(super) fn at(&self, x: f32, y: f32) -> Option<&Hit> {
        self.hits.iter().rev().find(|hit| hit.area.contains(x, y))
    }

    pub(super) fn press_at(&mut self, hwnd: HWND, x: f32, y: f32) {
        let Some(action) = self.at(x, y).map(|hit| hit.action) else {
            return;
        };
        if self.focus != Some(action) {
            self.focus = Some(action);
            self.mark_dirty();
        }
        unsafe { SetFocus(hwnd) };
        if action.is_scroll_thumb() {
            let grab_offset = y - self.thumb_y(action);
            self.drag = Some((action, grab_offset));
            unsafe { SetCapture(hwnd) };
            self.hot = Some(action);
            self.mark_dirty();
        } else {
            self.pressed = Some(action);
            unsafe { SetCapture(hwnd) };
            self.mark_dirty();
        }
    }

    pub(super) fn scrollbar(&self, action: Action) -> Option<Scrollbar> {
        match action {
            Action::ScrollThumbApps => Scrollbar::new(
                ui::APPS_ROWS,
                self.apks.len(),
                ui::APPS_VISIBLE,
                self.apps_top,
            ),
            Action::ScrollThumbInstalled => Scrollbar::new(
                ui::INSTALLED_ROWS,
                self.removal.packages().len(),
                ui::INSTALLED_VISIBLE,
                self.removal.top,
            ),
            _ => Scrollbar::new(
                ui::log_rows(self.confirm_clear_logs),
                self.logs.len(),
                ui::logs_visible(self.confirm_clear_logs),
                self.logs_top,
            ),
        }
    }

    pub(super) fn thumb_y(&self, action: Action) -> f32 {
        self.scrollbar(action).map_or(0., |bar| bar.thumb.y)
    }

    pub(super) fn move_pointer_drag(&mut self, _x: f32, y: f32) {
        if let Some((action, grab_offset)) = self.drag {
            let top = self
                .scrollbar(action)
                .map(|bar| bar.top_for(y, grab_offset));
            if let Some(top) = top {
                match action {
                    Action::ScrollThumbApps => self.apps_top = top,
                    Action::ScrollThumbInstalled => self.removal.top = top,
                    _ => self.logs_top = top,
                }
                self.mark_dirty();
            }
        }
    }

    pub(super) fn end_pointer_drag(&mut self, release: bool) {
        let Some(_) = self.drag.take() else { return };
        if release {
            unsafe { ReleaseCapture() };
        }
        self.hot = None;
        self.mark_dirty();
    }

    pub(super) fn scroll_wheel(&mut self, x: f32, y: f32, delta: i32) {
        let steps = (delta.abs() as f32 / 120.).ceil() as i32;
        let direction = -delta.signum() * steps;
        if direction == 0 {
            return;
        }
        if Area::contains(ui::LOGS_CARD, x, y) {
            self.scroll_logs(direction * 3);
        } else if self.dialog.is_none()
            && self.page == Page::Home
            && Area::contains(ui::APPS_CARD, x, y)
        {
            self.scroll_apps(direction * 3);
        } else if self.dialog.is_none()
            && self.page == Page::Installed
            && ui::INSTALLED_ROWS.contains(x, y)
        {
            self.scroll_installed(direction * 3);
        }
    }

    pub(super) fn scroll_apps(&mut self, delta: i32) {
        let last = self.apks.len().saturating_sub(ui::APPS_VISIBLE);
        self.apps_top = self
            .apps_top
            .checked_add_signed(delta as isize)
            .unwrap_or(0)
            .min(last);
        self.mark_dirty();
    }

    pub(super) fn scroll_logs(&mut self, delta: i32) {
        let visible = ui::logs_visible(self.confirm_clear_logs);
        let last = self.logs.len().saturating_sub(visible);
        self.logs_top = self
            .logs_top
            .checked_add_signed(delta as isize)
            .unwrap_or(0)
            .min(last);
        self.mark_dirty();
    }

    pub(super) fn move_focus(&mut self, backwards: bool) {
        let mut actions = Vec::new();
        for action in self
            .hits
            .iter()
            .map(|hit| hit.action)
            .filter(|action| action.tabbable())
        {
            if !actions.contains(&action) {
                actions.push(action);
            }
        }
        if actions.is_empty() {
            return;
        }
        let index = actions
            .iter()
            .position(|action| Some(*action) == self.focus);
        let next = if backwards {
            index
                .filter(|&i| i > 0)
                .map_or(actions.len() - 1, |i| i - 1)
        } else {
            index.map_or(0, |i| (i + 1) % actions.len())
        };
        self.focus = Some(actions[next]);
        self.mark_dirty();
    }

    pub(super) fn key(&mut self, key: u16) -> bool {
        if self.dialog == Some(Dialog::Code)
            && key == u16::from(b'V')
            && unsafe { GetKeyState(VK_CONTROL as i32) } < 0
        {
            self.paste_code();
            return true;
        }
        match key {
            VK_ESCAPE => {
                if self.confirm_clear_logs {
                    self.perform(Action::CancelClearLogs);
                } else if matches!(
                    self.removal.phase,
                    Phase::Confirming | Phase::Running { .. }
                ) {
                    self.perform(Action::InstalledCancel);
                } else if self.dialog.is_some() {
                    self.perform(Action::DialogClose);
                } else if self.page != Page::Home {
                    self.navigate(self.page);
                } else {
                    self.close();
                }
                true
            }
            VK_TAB => {
                let backwards = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
                self.move_focus(backwards);
                true
            }
            VK_RETURN | VK_SPACE => {
                if let Some(action) = self.focus.filter(|action| !action.is_text_input()) {
                    if self.hits.iter().any(|hit| hit.action == action) {
                        self.perform(action);
                    }
                    true
                } else {
                    false
                }
            }
            VK_BACK | VK_DELETE => {
                match self.focus {
                    Some(Action::Vin(index)) => {
                        if self.vin_digits[index] == b' ' && index > 0 && key == VK_BACK {
                            self.vin_digits[index - 1] = b' ';
                            self.focus = Some(Action::Vin(index - 1));
                        } else {
                            self.vin_digits[index] = b' ';
                        }
                        self.after_vin_edit();
                    }
                    Some(Action::Password) => {
                        self.settings.password.pop();
                        self.edit_settings();
                    }
                    Some(Action::Prefix) => {
                        self.settings.prefix.pop();
                        self.after_prefix_edit();
                    }
                    Some(Action::ServiceCode) if self.dialog == Some(Dialog::Code) => {
                        self.service_code.pop();
                        self.paste_failed = false;
                        self.mark_dirty();
                    }
                    _ => return false,
                }
                true
            }
            VK_UP | VK_DOWN => {
                let delta = if key == VK_UP { -3 } else { 3 };
                if matches!(
                    self.focus,
                    Some(
                        Action::CopyLogs
                            | Action::ClearLogs
                            | Action::ConfirmClearLogs
                            | Action::CancelClearLogs
                            | Action::ScrollLogs(_)
                            | Action::ScrollThumbLogs
                    )
                ) {
                    self.scroll_logs(delta);
                } else if self.dialog.is_none() && self.page == Page::Home {
                    self.scroll_apps(delta);
                } else if self.dialog.is_none() && self.page == Page::Installed {
                    self.scroll_installed(delta);
                } else {
                    return false;
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn utf16_char(&mut self, unit: u16) -> bool {
        if (0xd800..=0xdbff).contains(&unit) {
            self.high_surrogate = Some(unit);
            return true;
        }
        let high = self.high_surrogate.take();
        let mut units = high.into_iter().chain([unit]);
        let ch = char::decode_utf16(&mut units).find_map(Result::ok);
        ch.is_some_and(|ch| self.char(ch))
    }

    pub(super) fn char(&mut self, ch: char) -> bool {
        match self.focus {
            Some(Action::Vin(index)) if ch.is_ascii_digit() => {
                self.vin_digits[index] = ch as u8;
                self.focus = Some(Action::Vin((index + 1).min(3)));
                self.after_vin_edit();
            }
            Some(Action::Password)
                if !ch.is_control()
                    && self.settings.password.chars().count() < crate::model::PASSWORD_LIMIT =>
            {
                self.settings.password.push(ch);
                self.edit_settings();
            }
            Some(Action::Prefix)
                if crate::model::valid_prefix_char(ch)
                    && self.settings.prefix.chars().count() < crate::model::PREFIX_LIMIT =>
            {
                self.settings.prefix.push(ch);
                self.after_prefix_edit();
            }
            Some(Action::ServiceCode)
                if self.dialog == Some(Dialog::Code)
                    && ch.is_ascii_alphanumeric()
                    && self.service_code.len() < self.settings.code_length.limit() =>
            {
                self.service_code.push(ch);
                self.paste_failed = false;
                self.mark_dirty();
            }
            _ => return false,
        }
        true
    }

    /// The prefix is part of the value the code is calculated from, so the
    /// offered codes follow every keystroke in it.
    pub(super) fn after_prefix_edit(&mut self) {
        self.refresh_pins(pin::china_date());
        self.edit_settings();
    }

    pub(super) fn after_vin_edit(&mut self) {
        self.refresh_pins(pin::china_date());
        self.sync_vin_step();
        self.edit_settings();
    }
}

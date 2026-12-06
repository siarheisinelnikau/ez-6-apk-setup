//! Starting the app: initialization, the Win32 window class, and the APK picker.

use super::*;

pub(super) fn run_window(update_failure: Option<String>) -> Result<()> {
    run_window_with(update_failure, None)
}

pub(super) fn run_replacement(restart: updates::Restart) -> Result<()> {
    start_window(None, None, Some(restart))
}

pub(super) fn run_demo(appearance: (Language, Theme)) -> Result<()> {
    let _gdi = GdiPlus::start()?;
    let window = create_window()?;
    let mut app = preview(window, "progress", appearance)?;
    app.launch = Launch::Demo;
    app.place(null());
    run_message_loop(app)
}

/// The window, optionally with an emulated head unit in place of a car. The
/// emulator is handed to the window rather than started here because the
/// window has to keep it alive for as long as it may be asked a question.
pub(super) fn run_window_with(
    update_failure: Option<String>,
    emulator: Option<crate::adb::emulator::Head>,
) -> Result<()> {
    start_window(update_failure, emulator, None)
}

fn start_window(
    update_failure: Option<String>,
    emulator: Option<crate::adb::emulator::Head>,
    restart: Option<updates::Restart>,
) -> Result<()> {
    let _gdi = GdiPlus::start()?;
    let window = create_window()?;
    let mut app = App::new(window, Settings::default());
    match crate::model::load_settings() {
        Ok(Some(mut settings)) => {
            let notes = settings.repair();
            app.settings = settings;
            app.load_vin();
            for note in notes {
                app.log(note.to_owned());
            }
        }
        Ok(None) => {}
        Err(error) => {
            app.settings_saved = false;
            app.log(format!("Could not read preferences: {error:#}"));
        }
    }
    app.log_text("> Start Mazda EZ-6", "> Запуск Mazda EZ-6");
    if let Some(emulator) = emulator {
        let adb = emulator.adb();
        app.emulator = Some(emulator);
        app.adb = Some(adb);
        app.log_text(
            "> Emulated head unit: the installation workflow only",
            "> Эмулятор ГУ: только сценарий установки",
        );
    }
    app.update_restart = restart;
    if app.update_restart.is_none() {
        app.refresh_devices();
    }
    if let Some(error) = update_failure {
        app.update = UpdateDisplay::RestartFailed;
        app.log_text(
            "< Update failed. The previous version was reopened.",
            "< Обновление не удалось. Открыта предыдущая версия.",
        );
        if !error.is_empty() {
            app.log(format!("< Update: {error}"));
        }
    } else if app.update_restart.is_none() && app.settings.check_on_startup {
        app.check_update();
    }
    app.place(null());
    run_message_loop(app)
}

#[cfg(feature = "dev-tools")]
pub(super) fn run_diagnostics(path: PathBuf, show_splash: bool) -> Result<()> {
    let _gdi = GdiPlus::start()?;
    let window = create_window()?;
    let mut app = preview(window, "populated", (Language::English, Theme::Graphite))?;
    app.settings.show_splash_on_launch = show_splash;
    app.animate = true;
    app.place(null());
    app.diagnostic = Some(RenderDiagnostic {
        path,
        phase: 0,
        stats: RenderStats::default(),
        splash_visible_for: Duration::ZERO,
        reveal_prepare_time: Duration::ZERO,
        samples: Vec::new(),
    });
    run_message_loop(app)
}

pub(super) fn create_window() -> Result<HWND> {
    let instance = unsafe { GetModuleHandleW(null()) };
    let class = instance::window_class();
    let title = wide("EZ-6 APK Setup, Language & Time Zone");
    // MAKEINTRESOURCEW for the icon embedded by winresource.
    let icon = std::ptr::without_provenance(1);
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(instance, icon),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            bail!("Register the installer window");
        }
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            ui::WIDTH,
            ui::HEIGHT,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            bail!("Create the installer window");
        }
        let small_icon = LoadImageW(
            instance,
            icon,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        if !small_icon.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small_icon as isize);
        }
        let corner = DWMWCP_ROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corner).cast::<std::ffi::c_void>(),
            size_of_val(&corner) as u32,
        );
        Ok(hwnd)
    }
}

pub(super) fn pick_apks(owner: HWND, language: Language) -> Result<Vec<PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let filter = crate::http::wide(
        "APK, XAPK, APKM, APKS files\0*.apk;*.xapk;*.apkm;*.apks\0All files\0*.*\0",
    );
    let title = wide(language.text(
        "Choose APK or bundle files",
        "Выберите APK или bundle-файлы",
    ));
    let mut buffer = vec![0_u16; 32 * 1024];
    let mut open = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut open) == 0 {
            let code = CommDlgExtendedError();
            if code == FNERR_BUFFERTOOSMALL {
                bail!(
                    "{}",
                    language.text(
                        "Too many APK files were selected. Add them in smaller batches.",
                        "Выбрано слишком много APK. Добавляйте файлы меньшими партиями.",
                    )
                );
            }
            if code != 0 {
                bail!("Windows file picker error {code:#06x}");
            }
            return Ok(Vec::new());
        }
    }
    // The buffer contains one full path or a directory followed by NUL-separated names.
    let mut parts: Vec<PathBuf> = Vec::new();
    for chunk in buffer.split(|&c| c == 0) {
        if chunk.is_empty() {
            break;
        }
        parts.push(std::ffi::OsString::from_wide(chunk).into());
    }
    if parts.len() <= 1 {
        return Ok(parts);
    }
    let directory = parts.remove(0);
    Ok(parts.into_iter().map(|name| directory.join(name)).collect())
}

pub(super) fn animations_enabled() -> bool {
    let mut enabled = 0_i32;
    let supported = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    supported != 0 && enabled != 0
}

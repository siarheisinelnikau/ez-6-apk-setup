//! Starting the app: command line, window class, and the message loop host.

use super::*;

pub fn run() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let action = arguments.next().unwrap_or_default();
    let action = action.to_str().context("Invalid Unicode argument")?;
    match action {
        "--apply-update" => {
            let arguments = arguments.collect::<Vec<_>>();
            if arguments.len() != 4 {
                bail!("Expected 4 arguments for --apply-update");
            }
            let encode = |value: &std::ffi::OsString| -> Result<String> {
                Ok(value
                    .to_str()
                    .context("Invalid Unicode argument")?
                    .to_owned())
            };
            let installed = PathBuf::from(&arguments[0]);
            let key = encode(&arguments[1])?;
            let pid: u32 = encode(&arguments[2])?.parse()?;
            let hash = encode(&arguments[3])?;
            // A failure is shown by `report_failure`, like any other that
            // ends the process.
            updates::apply(&installed, &key, pid, &hash)
        }
        "--cleanup-update" => {
            updates::cleanup(&string_arg(&mut arguments));
            run_window(None)
        }
        "--update-failed" => {
            updates::cleanup(&string_arg(&mut arguments));
            run_window(Some(string_arg(&mut arguments)))
        }
        #[cfg(feature = "dev-tools")]
        "--screenshot" => {
            let path = arguments
                .next()
                .context("Expected a screenshot output path")?;
            let screen = string_arg(&mut arguments);
            let scale = string_arg(&mut arguments);
            let scale = if scale.is_empty() { 1. } else { scale.parse()? };
            let appearance = parse_appearance(&mut arguments)?;
            let sample = string_arg(&mut arguments);
            let sample = (!sample.is_empty())
                .then(|| sample.parse::<f32>())
                .transpose()?;
            screenshot(&PathBuf::from(path), &screen, scale, appearance, sample)
        }
        "--demo" => {
            let appearance = parse_appearance(&mut arguments)?;
            let _gdi = GdiPlus::start()?;
            let window = create_window()?;
            let mut app = preview(window, "progress", appearance)?;
            app.launch = Launch::Demo;
            app.place(null());
            run_message_loop(app)
        }
        #[cfg(feature = "dev-tools")]
        "--render-diagnostics" => {
            let path = arguments
                .next()
                .context("Expected a diagnostics output path")?;
            run_diagnostics(path.into())
        }
        "--emulated-head-unit" => {
            let emulator = crate::adb::emulator::Head::fresh()?;
            run_window_with(None, Some(emulator))
        }
        "" => run_window(None),
        _ => bail!("Unknown arguments"),
    }
}

/// Tells the operator why the program ended. The release build has no
/// console, so without a message box a window that fails to open, or an
/// update that could not be applied, would simply never appear. The developer
/// harnesses run unattended and keep to stderr, where a box would hang them.
pub fn report_failure(error: &anyhow::Error) {
    let message = format!("{error:#}");
    eprintln!("{message}");
    let harness = std::env::args_os()
        .nth(1)
        .is_some_and(|action| action == "--screenshot" || action == "--render-diagnostics");
    if harness {
        return;
    }
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(&message).as_ptr(),
            wide("EZ-6 APK Setup").as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

pub(super) fn string_arg(arguments: &mut impl Iterator<Item = std::ffi::OsString>) -> String {
    arguments
        .next()
        .and_then(|value| value.to_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(super) fn parse_appearance(
    arguments: &mut impl Iterator<Item = std::ffi::OsString>,
) -> Result<(Language, Theme)> {
    let language = match string_arg(arguments).as_str() {
        "" | "en" => Language::English,
        "ru" => Language::Russian,
        _ => bail!("Expected a language of en or ru"),
    };
    let theme = match string_arg(arguments).as_str() {
        "" | "graphite" => Theme::Graphite,
        "amber" => Theme::Amber,
        _ => bail!("Expected a theme of graphite or amber"),
    };
    Ok((language, theme))
}

pub(super) fn run_window(update_failure: Option<String>) -> Result<()> {
    run_window_with(update_failure, None)
}

/// The window, optionally with an emulated head unit in place of a car. The
/// emulator is handed to the window rather than started here because the
/// window has to keep it alive for as long as it may be asked a question.
pub(super) fn run_window_with(
    update_failure: Option<String>,
    emulator: Option<crate::adb::emulator::Head>,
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
    app.refresh_devices();
    if let Some(error) = update_failure {
        app.update = UpdateDisplay::RestartFailed;
        app.log_text(
            "< Update failed. The previous version was reopened.",
            "< Обновление не удалось. Открыта предыдущая версия.",
        );
        if !error.is_empty() {
            app.log(format!("< Update: {error}"));
        }
    } else if app.settings.check_on_startup {
        app.check_update();
    }
    app.place(null());
    run_message_loop(app)
}

#[cfg(feature = "dev-tools")]
pub(super) fn run_diagnostics(path: PathBuf) -> Result<()> {
    let _gdi = GdiPlus::start()?;
    let window = create_window()?;
    let mut app = preview(window, "populated", (Language::English, Theme::Graphite))?;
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
    let class = wide(CLASS);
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
    let filter = crate::http::wide("APK files\0*.apk\0");
    let title = wide(language.text("Choose APK files", "Выберите файлы APK"));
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

//! Routes launch options to the desktop window or isolated tools.

#[cfg(feature = "dev-tools")]
use super::startup::run_diagnostics;
use super::startup::{run_demo, run_window, run_window_with};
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
        "--cleanup-update" => run_primary(|| {
            updates::cleanup(&string_arg(&mut arguments));
            run_window(None)
        }),
        "--finish-update" => {
            let restart = updates::Restart::new(string_arg(&mut arguments))?;
            let _lease = instance::acquire()?
                .context("The updated app could not acquire its instance lease")?;
            startup::run_replacement(restart)
        }
        "--update-failed" => run_primary(|| {
            updates::cleanup(&string_arg(&mut arguments));
            run_window(Some(string_arg(&mut arguments)))
        }),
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
            run_primary(|| run_demo(appearance))
        }
        #[cfg(feature = "dev-tools")]
        "--render-diagnostics" => {
            let path = arguments
                .next()
                .context("Expected a diagnostics output path")?;
            let show_splash = match string_arg(&mut arguments).as_str() {
                "" => true,
                "--no-splash" => false,
                _ => bail!("Expected --no-splash or no additional argument"),
            };
            run_primary(|| run_diagnostics(path.into(), show_splash))
        }
        "--emulated-head-unit" => run_primary(|| {
            let emulator = crate::adb::emulator::Head::fresh()?;
            run_window_with(None, Some(emulator))
        }),
        "" => run_primary(|| run_window(None)),
        _ => bail!("Unknown arguments"),
    }
}

fn run_primary(run: impl FnOnce() -> Result<()>) -> Result<()> {
    // Keep ownership through window shutdown. Offscreen capture and the updater
    // helper have their own entry points and never start a primary window.
    let Some(_lease) = instance::acquire()? else {
        return Ok(());
    };
    if updates::restart_in_progress()? {
        return Ok(());
    }
    updates::clean_inactive_helpers();
    run()
}

/// Tells the operator why the program ended. The release build has no
/// console, so without a message box a window that fails to open, or an
/// update that could not be applied, would simply never appear. The developer
/// harnesses run unattended and keep to stderr, where a box would hang them.
pub fn report_failure(error: &anyhow::Error) {
    let message = format!("{error:#}");
    eprintln!("{message}");
    let harness = std::env::args_os().nth(1).is_some_and(|action| {
        action == "--screenshot" || action == "--render-diagnostics" || action == "--finish-update"
    });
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

fn string_arg(arguments: &mut impl Iterator<Item = std::ffi::OsString>) -> String {
    arguments
        .next()
        .and_then(|value| value.to_str().map(str::to_owned))
        .unwrap_or_default()
}

fn parse_appearance(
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

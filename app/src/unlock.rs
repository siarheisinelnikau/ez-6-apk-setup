//! Preparing the firmware's installer: the payload string, the two scripts
//! that plant and remove it, and the two settings that say whether it worked.
//!
//! These are the two operations the **Prepare for installation** card names:
//!
//! - **Android settings** — `hidden_api_blacklist_exemptions`, the setting the
//!   firmware itself carries. The system server hands its value to zygote, and
//!   zygote reads the argument list that follows it. Planting a payload there
//!   raises a separate process as uid 1000 (`u:r:system_app:s0`) listening on
//!   a local port: a shell that may write system properties. Nothing about the
//!   payload replaces the application that triggered it, and nothing it runs
//!   outlives the head unit's next start.
//! - **Install policy** — `sys.config.app_install_disabled`, the property the
//!   package manager reads at its own startup. While it reads `true` the
//!   firmware checks both the ADB whitelist and the allowed installer, and
//!   answers `not support adb install <package>`; setting it to `false`
//!   switches both checks off. The property belongs to the system context, so
//!   an ordinary ADB shell (uid 2000, `u:r:shell:s0`) is refused by SELinux —
//!   which is the whole reason the setting above is planted first.
//!
//! The two run as **one confirmed procedure**, in this order: plant the
//! setting, write the property through the raised shell, then clean the
//! setting up again. The cleanup is a separate call on purpose, so that a
//! cancellation between the two still leaves the head unit clean, and so the
//! operator sees which of the two operations finished.
//!
//! What this module fixes, from the recipe that proved itself on the car:
//!
//! - `--runtime-flags=2049`, the value the firmware's own tool uses. The
//!   larger flags used earlier in development desynchronised AMS from zygote
//!   and left the screen black after a restart.
//! - No `exec` of the triggered application. The payload only listens; the
//!   application zygote was asked for is started by itself.
//! - The cleanup is checked: the setting must read `null` afterwards, and is
//!   deleted a second time if it does not. A payload left armed in the setting
//!   is what zygote replays at every start, which is how a head unit once came
//!   up with a black screen and no ADB.
//!
//! The property is *not* restarted here. `ctl.restart zygote` applies it, and
//! also drops USB back to Host, so the operator decides when that happens.

/// What a preparation ended as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unlock {
    /// The property already read `false`: nothing was planted and nothing
    /// changed on the head unit.
    Ready,
    /// The property was set to `false` through the raised shell, and the
    /// setting was read back as `null`.
    Unlocked,
    /// The property did not change. The text is what the head unit said, which
    /// is the whole point: a preparation that failed has to name itself.
    Blocked {
        /// Whether the policy read `false` afterwards. A pass that switched it
        /// and then left the payload armed failed one operation, not both.
        policy: bool,
        /// Whether the payload was still armed in the setting afterwards, which
        /// is the state zygote would replay at the next start.
        armed: bool,
        /// What the head unit printed that explains the refusal.
        reason: String,
    },
}

impl std::fmt::Display for Unlock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ready => formatter.write_str("the installer checks were already off"),
            Self::Unlocked => formatter.write_str("the installer checks are off"),
            Self::Blocked { reason, armed, .. } => {
                write!(formatter, "the installer checks are still on: {reason}")?;
                if *armed {
                    formatter.write_str(", and the payload is still armed")?;
                }
                Ok(())
            }
        }
    }
}

/// The setting whose value zygote turns into an argument list — the card's
/// **Android settings** operation.
pub const SETTING: &str = "hidden_api_blacklist_exemptions";

/// The property the package manager reads at its own startup — the card's
/// **Install policy** operation.
pub const PROPERTY: &str = "sys.config.app_install_disabled";

/// The value of that property which switches the installer checks off.
pub const PROPERTY_OFF: &str = "false";

/// The script uploaded for one preparation. It is a delivery vehicle: every
/// run pushes it again and removes it once the verdict is in.
pub const SCRIPT: &str = "/data/local/tmp/ez6-prepare.sh";

/// The script the head unit runs, shipped as a file and pushed per pass.
const TEMPLATE: &str = include_str!("../Assets/ez6-prepare.sh");

///
/// The file carries its own values — the setting, the property, the value
/// and the port are written out where they are used, so a person reading
/// the file on the car sees them. The program reaches the same names
/// through the constants above, and
/// `the_file_carries_the_values_the_program_uses` holds the two together.
///
/// The file is a delivery vehicle: every pass pushes it again, and the
/// verdict comes from the program's own read-back commands, never from
/// this script. Line endings are "\n": the head unit's `sh` does not excuse "\r\n".
pub fn script() -> String {
    TEMPLATE.replace("\r\n", "\n")
}

/// One line of a script's answer, as `prop=<value>` or `setting=<value>`.
pub fn reported<'a>(output: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");

    output.lines().map(str::trim).find_map(|line| {
        line.strip_prefix(&prefix)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::expect_used,
        reason = "a test reports a problem by panicking, and expect is the shortest way to say which assertion failed"
    )]
    use super::*;

    /// The payload as the file writes it: the value between the quotes of
    /// the `settings put` command. The file is the only copy.
    fn planted_payload() -> String {
        let script = script();
        let opening = format!("{SETTING} '");
        let start = script.find(&opening).expect("the payload is planted") + opening.len();
        let end = script[start..]
            .find("'")
            .map_or(script.len(), |offset| start + offset);
        script[start..end].to_string()
    }
    use anyhow::Result;

    /// The flags that once left the screen black are the ones this module must
    /// not grow again: they reach zygote with every application start, so a
    /// wrong value is a wrong value on every boot.
    #[test]
    fn the_payload_raises_a_listener_with_the_firmware_flags() {
        let payload = planted_payload();
        assert!(payload.contains("--runtime-flags=2049"), "{payload}");
        assert!(!payload.contains("43267"), "{payload}");
        assert!(
            payload.contains("toybox nc -s 127.0.0.1 -p 4321 -L"),
            "{payload}"
        );
        // The listener is a system process, which is the only reason for it.
        assert!(payload.contains("--setuid=1000"), "{payload}");
        assert!(payload.contains("--setgid=1000"), "{payload}");
    }

    /// A payload that runs the triggered application hands zygote a pid the
    /// activity manager never asked for. The listener is the whole job.
    #[test]
    fn the_payload_never_runs_the_application_it_triggered() {
        let payload = planted_payload();
        for forbidden in ["exec", "boot.sh", "app_process", "ActivityThread"] {
            assert!(
                !payload.contains(forbidden),
                "the payload must not run {forbidden}: {payload}"
            );
        }
    }

    /// The argument count on the second line is what zygote reads next, so a
    /// new option in the payload has to be counted.
    #[test]
    fn the_payload_counts_its_own_arguments() -> Result<()> {
        let payload = planted_payload();
        let payload: Vec<&str> = payload.lines().collect();
        let declared: usize = payload[1]
            .parse()
            .map_err(|error| anyhow::anyhow!("the argument count is not a number: {error}"))?;
        // The count includes the `--invoke-with` command itself.
        let options = payload.len() - 2;
        assert_eq!(
            declared, options,
            "the payload declares {declared} of {options}"
        );
        assert!(
            payload
                .last()
                .is_some_and(|line| line.starts_with("toybox nc")),
            "{payload:?}"
        );
        Ok(())
    }

    /// The script does what only a shell on the car can do: write the payload
    /// and speak to the raised shell. Everything else is a program command,
    /// so the file carries no settlement and no branch.
    #[test]
    fn the_script_stays_inside_the_shell_on_the_car() {
        let script = script();
        assert!(
            !script.contains("case "),
            "the script takes no mode: {script}"
        );
        assert!(
            !script.contains("settings delete"),
            "the settlement is the program's: {script}"
        );
        assert!(
            !script.contains("settings get"),
            "the read-back is the program's: {script}"
        );
        // What it does keep is the property report, because the caller
        // cross-checks it against its own getprop.
        assert!(
            script.contains(&format!(r#"echo "prop=$(getprop {PROPERTY})""#)),
            "{script}",
        );
    }

    /// The order inside the file is the order that matters: plant, wait for
    /// zygote, ask the shell it raised, wait, and report. One connection —
    /// the recipe this was taken from makes exactly one.
    #[test]
    fn the_pass_asks_the_raised_shell_once() {
        let script = script();
        let plant = script.find("settings put global").expect("the payload");
        let wait = script.find("sleep 2").expect("the wait for zygote");
        let ask = script.find("toybox nc -w 10").expect("the connection");
        let report = script.find(r#"echo "prop="#).expect("the report");
        assert!(plant < wait && wait < ask && ask < report, "{script}");
        assert_eq!(
            script.matches("toybox nc -w 10 127.0.0.1 4321").count(),
            1,
            "one connection: {script}",
        );
        assert!(
            script.contains(&format!("failed to switch {PROPERTY} to {PROPERTY_OFF}")),
            "the refusal is named: {script}",
        );
    }

    /// The file is shipped and the constants of this module are substituted
    /// into it, so a placeholder left in the rendered script would reach the
    /// head unit as a literal `@PAYLOAD@`.
    #[test]
    fn the_file_carries_the_values_the_program_uses() {
        let script = script();
        assert!(!script.contains('@'), "a placeholder is left: {script}");
        // The file writes them out where they are used, and the program reads
        // the same names through its own constants: this is what keeps the two
        // copies of the truth from drifting apart.
        for expected in [SETTING, PROPERTY, PROPERTY_OFF, "4321"] {
            assert!(script.contains(expected), "missing {expected}: {script}");
        }
        assert!(
            script.contains(&format!("settings put global {SETTING} '")),
            "the setting is planted by name: {script}"
        );
        assert!(
            script.contains("toybox nc -w 10 127.0.0.1 4321"),
            "the shell is asked on the port the payload listens on: {script}"
        );
        assert!(
            !planted_payload().is_empty(),
            "the payload is in the file: {script}"
        );
    }

    /// The note precedes the report the caller cross-checks, so the cause is
    /// in the log before the value.
    #[test]
    fn the_note_precedes_the_report() {
        let script = script();
        let note = script.find("note=").expect("a note is present");
        let verdict = script
            .find(r#"echo "prop="#)
            .expect("the report is present");
        assert!(note < verdict, "the note is printed before the report");
    }

    /// The property is applied by restarting the framework, which drops USB.
    /// That decision belongs to the operator, so the script does not take it.
    #[test]
    fn the_script_does_not_restart_the_head_unit() {
        let script = script();
        for forbidden in ["ctl.restart", "reboot", "sleep 30"] {
            assert!(
                !script.contains(forbidden),
                "the script must not restart the head unit with {forbidden}: {script}"
            );
        }
    }

    #[test]
    fn the_script_is_written_with_unix_line_endings() {
        assert!(
            !script().contains('\r'),
            "the head unit's sh reads \\r\\n badly"
        );
    }

    #[test]
    fn a_reported_value_is_read_back_from_the_scripts_answer() {
        let output = "uid=1000(system)\nprop=false\nsetting=null\n";
        assert_eq!(reported(output, "prop"), Some("false"));
        assert_eq!(reported(output, "setting"), Some("null"));
        assert_eq!(reported(output, "missing"), None);
        assert_eq!(reported("prop=\n", "prop"), None);
    }

    /// A blocked preparation says so, and says whether the payload was left
    /// behind — the two answers an operator needs after a failure.
    #[test]
    fn a_blocked_result_reports_the_reason_and_the_residue() {
        let blocked = Unlock::Blocked {
            policy: false,
            reason: "the listener never answered".to_owned(),
            armed: true,
        };
        let text = blocked.to_string();
        assert!(text.contains("the listener never answered"), "{text}");
        assert!(text.contains("still armed"), "{text}");
        assert_eq!(
            Unlock::Ready.to_string(),
            "the installer checks were already off"
        );
        assert_eq!(Unlock::Unlocked.to_string(), "the installer checks are off");
    }
}

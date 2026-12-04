//! Read-only checks for packages whose code Android shares across profiles.

use super::{Adb, SHELL_TIMEOUT};
use crate::apk::valid_package_name;
use anyhow::{ensure, Context, Result};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

impl Adb {
    pub(crate) fn require_packages_outside_other_profiles(
        &self,
        transport: u64,
        packages: &[&str],
        cancelled: &AtomicBool,
        log: &mut impl FnMut(String),
    ) -> Result<bool> {
        if cancelled.load(Ordering::Acquire) {
            return Ok(false);
        }
        ensure!(
            packages.iter().all(|package| valid_package_name(package)),
            "Invalid selected Android package name"
        );
        let transport = transport.to_string();
        let target = ["-t", transport.as_str()];
        let users = self
            .profile_query(target, &["pm", "list", "users"], log)
            .context("Read Android profiles")?;
        for id in parse_user_ids(&users)?.into_iter().filter(|&id| id != 0) {
            let user = id.to_string();
            for package in packages {
                if cancelled.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let output = self
                    .profile_query(
                        target,
                        // Include hidden installed packages and retained records.
                        &["pm", "list", "packages", "-u", "--user", &user, package],
                        log,
                    )
                    .with_context(|| format!("Check {package} in Android user {id}"))?;
                ensure!(
                    !contains_package(&output, package)?,
                    "{package} is known in Android user {id}. Android may share its code or permissions with that profile"
                );
            }
        }
        Ok(!cancelled.load(Ordering::Acquire))
    }

    fn profile_query(
        &self,
        target: [&str; 2],
        args: &[&str],
        log: &mut impl FnMut(String),
    ) -> Result<String> {
        // The reply includes profile display names or another profile's app names.
        let output = self
            .shell_for(target, args, "", SHELL_TIMEOUT, &mut |line| {
                if line.starts_with("> ") {
                    log(line);
                }
            })
            .inspect_err(|_| log("< ADB profile query did not complete".to_owned()))?;
        log(format!(
            "< [exit {}] Android profile query",
            output.status.code().unwrap_or(-1)
        ));
        ensure!(
            output.status.success() && output.stderr.is_empty(),
            "ADB did not return a clean profile response"
        );
        String::from_utf8(output.stdout).context("Decode Android profile response")
    }
}

fn parse_user_ids(output: &str) -> Result<BTreeSet<u32>> {
    let mut lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    ensure!(
        lines.next() == Some("Users:"),
        "Missing Android profile list"
    );
    let mut ids = BTreeSet::new();
    for line in lines {
        let (record, state) = line
            .strip_prefix("UserInfo{")
            .and_then(|line| line.rsplit_once('}'))
            .context("Invalid Android profile record")?;
        ensure!(
            matches!(state, "" | " running"),
            "Invalid Android profile state"
        );
        let (id, fields) = record.split_once(':').context("Missing Android user ID")?;
        let (name, flags) = fields
            .rsplit_once(':')
            .context("Missing Android profile flags")?;
        ensure!(
            !name.chars().any(char::is_control)
                && (1..=8).contains(&flags.len())
                && flags.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid Android profile record"
        );
        let parsed = id.parse::<u32>().context("Invalid Android user ID")?;
        ensure!(
            i32::try_from(parsed).is_ok() && id == parsed.to_string(),
            "Invalid Android user ID"
        );
        ensure!(ids.insert(parsed), "Duplicate Android user ID");
    }
    ensure!(
        ids.contains(&0),
        "Android profile list did not include user 0"
    );
    Ok(ids)
}

fn contains_package(output: &str, expected: &str) -> Result<bool> {
    let mut packages = BTreeSet::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let name = line
            .strip_prefix("package:")
            .filter(|name| valid_package_name(name))
            .context("Invalid Android profile package record")?;
        ensure!(packages.insert(name), "Duplicate Android profile package");
    }
    Ok(packages.contains(expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_android_profile_ids_without_using_display_names() -> Result<()> {
        let output =
            "Users:\r\n\tUserInfo{0:Owner:c13} running\r\n\tUserInfo{10:Work: East:1030}\r\n";
        assert_eq!(parse_user_ids(output)?, BTreeSet::from([0, 10]));
        Ok(())
    }

    #[test]
    fn rejects_incomplete_and_malformed_profile_lists() {
        for output in [
            "",
            "Users:\nUserInfo{10:Work:1030}\n",
            "Users:\nUserInfo{0:Owner:c13}\nUserInfo{0:Second:c13}\n",
            "Users:\nUserInfo{0:Owner:c13}\nUserInfo{+10:Invalid:c13}\n",
            "Users:\nUserInfo{0:Owner:c13}\nUserInfo{10:Work:invalid}\n",
            "Users:\nUserInfo{0:Owner:c13}\nUserInfo{10:Work:1030} unknown\n",
            "Users:\nUserInfo{0:Owner:c13}\nError: could not read profiles\n",
        ] {
            assert!(parse_user_ids(output).is_err(), "{output:?}");
        }
    }

    #[test]
    fn matches_only_the_exact_package_in_a_clean_profile_reply() -> Result<()> {
        let package = "com.example.app";
        assert!(!contains_package("", package)?);
        assert!(!contains_package(
            "package:com.example.app.extra\r\n",
            package
        )?);
        assert!(contains_package(
            "package:com.example.app.extra\npackage:com.example.app\n",
            package,
        )?);
        assert!(contains_package("package:com.example.app\nError: read failed", package).is_err());
        assert!(contains_package("package:com.example.app with extra fields\n", package).is_err());
        assert!(contains_package(
            "package:com.example.app\npackage:com.example.app\n",
            package
        )
        .is_err());
        Ok(())
    }
}

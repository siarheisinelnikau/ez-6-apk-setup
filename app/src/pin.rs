//! The service code the engineering menu of the EZ-6 asks for.
//!
//! The code is a slice of the SHA-256 of `{prefix}{last four VIN digits}{MM}{DD}`,
//! read as hexadecimal from an offset that moves with the day, so a code is
//! only good for the day it was printed for. The prefix depends on the model
//! and the firmware: an empty one is the eight-character code of the EZ-6
//! before OS 3.0, while `C385`, `C385_MCA`, and `S202` give the
//! twelve-character codes of the newer builds.
//!
//! The day is counted on the head unit's own clock, which is China time
//! (UTC+8) and has no clock changes. A code printed for yesterday keeps
//! working until the head unit rolls its own date over, so the window offers
//! three days at once.

use sha2::{Digest, Sha256};
use time::{Date, Duration, OffsetDateTime};

/// The length of the code the EZ-6 engineering menu asks for with an empty
/// prefix; the newer builds ask for twelve characters.
pub const BASE_LENGTH: usize = 8;
/// The length the builds with a model prefix (OS 3.1 and newer) ask for.
pub const PREFIXED_LENGTH: usize = 12;

/// The code length the engineering menu of the firmware a prefix stands for
/// asks for.
pub fn length_for_prefix(prefix: &str) -> usize {
    if prefix.is_empty() {
        BASE_LENGTH
    } else {
        PREFIXED_LENGTH
    }
}

/// Today on the head unit's clock: China time, UTC+8.
pub fn china_date() -> Date {
    (OffsetDateTime::now_utc() + Duration::hours(8)).date()
}

/// The code for one day: `length` hexadecimal characters of
/// `SHA-256("{prefix}{vin4}{MM}{DD}")` starting after the day number, one
/// character further along whenever the digest begins with a zero.
pub fn code_for(prefix: &str, vin4: u16, date: Date, length: usize) -> String {
    let payload = format!(
        "{prefix}{vin4:04}{:02}{:02}",
        u8::from(date.month()),
        date.day()
    );
    let digest = Sha256::digest(payload.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let offset = date.day() as usize + 1 + usize::from(digest.starts_with('0'));
    digest
        .chars()
        .skip(offset)
        .take(length.min(digest.len()))
        .collect()
}

/// The codes for the three days around a date, as `(date, code)` pairs with
/// the given date in the middle.
pub struct Pins {
    pub items: [(String, String); 3],
}

pub fn pins(date: Date, prefix: &str, vin4: u16, length: usize) -> Pins {
    let days = [
        date.previous_day().unwrap_or(date),
        date,
        date.next_day().unwrap_or(date),
    ];
    Pins {
        items: days.map(|day| {
            (
                format!(
                    "{:04}-{:02}-{:02}",
                    day.year(),
                    u8::from(day.month()),
                    day.day()
                ),
                code_for(prefix, vin4, day, length),
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "a test reports a problem by panicking, and unwrap is the shortest way to say which assertion failed"
    )]
    use super::*;
    use time::Month::{December, November};

    fn date(year: i32, month: time::Month, day: u8) -> Date {
        Date::from_calendar_date(year, month, day).unwrap()
    }

    #[test]
    fn the_code_is_a_slice_of_the_digest_after_the_day() {
        // sha256("19621130") =
        //   6e84630e82f0c9fd0d3b5f480b88327928c48505a80ab9d720a5cd595bbed526
        //   offset 30 + 1 = 31, eight characters -> "928c4850"
        assert_eq!(code_for("", 1962, date(2026, November, 30), 8), "928c4850");
    }

    #[test]
    fn the_model_prefixes_give_the_twelve_character_codes() {
        let day = date(2026, November, 30);
        assert_eq!(code_for("C385", 1962, day, 12), "5f2dbec02e42");
        assert_eq!(code_for("C385_MCA", 1962, day, 12), "e8e299446ba1");
        assert_eq!(code_for("S202", 1962, day, 12), "7b048e8b133b");
    }

    #[test]
    fn the_code_moves_with_the_day() {
        assert_eq!(code_for("", 1962, date(2026, November, 27), 8), "d056961d");
        assert_eq!(code_for("", 1962, date(2026, November, 28), 8), "48fc3bcd");
    }

    #[test]
    fn the_vin_is_read_as_four_digits() {
        // The head unit is shown VIN …0007, so the leading zero belongs to the
        // code: without the padding the same car would get a different one.
        // sha256("00071130") starts 6e230f84…, offset 31 -> "29ca13da".
        assert_eq!(code_for("", 7, date(2026, November, 30), 8), "29ca13da");
        assert_ne!(
            code_for("", 7, date(2026, November, 30), 8),
            code_for("", 70, date(2026, November, 30), 8)
        );
    }

    #[test]
    fn the_three_days_are_offered_around_the_head_unit_date() {
        let pins = pins(date(2026, November, 30), "", 1962, 8);
        assert_eq!(
            pins.items,
            [
                (
                    "2026-11-29".to_owned(),
                    code_for("", 1962, date(2026, November, 29), 8)
                ),
                ("2026-11-30".to_owned(), "928c4850".to_owned()),
                (
                    "2026-12-01".to_owned(),
                    code_for("", 1962, date(2026, December, 1), 8)
                ),
            ]
        );
    }

    #[test]
    fn the_prefix_decides_the_length_the_menu_asks_for() {
        assert_eq!(length_for_prefix(""), 8);
        assert_eq!(length_for_prefix("C385"), 12);
        assert_eq!(length_for_prefix("C385_MCA"), 12);
    }

    /// A digest that starts with a zero moves the slice one character on.
    /// sha256("00061130") = 0be77bb5…, so the offset is 30 + 1 + 1 = 32.
    #[test]
    fn a_digest_starting_with_zero_shifts_the_slice() {
        let day = date(2026, November, 30);
        let digest = Sha256::digest(b"00061130")
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        assert!(digest.starts_with('0'));
        assert_eq!(code_for("", 6, day, 8), &digest[32..40]);
    }

    #[test]
    fn a_shorter_selection_is_a_prefix_of_a_longer_one() {
        let day = date(2026, November, 30);
        let long = code_for("C385", 1962, day, 12);
        assert_eq!(code_for("C385", 1962, day, 8), &long[..8]);
    }
}

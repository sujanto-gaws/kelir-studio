//! The numbers a manifest may not hold (PMS 1.1.0 §2.1, R-2; S5).
//!
//! The checksum is of the manifest's RFC 8785 form, which writes every number
//! as the IEEE 754 double nearest it. A reader that holds whole numbers and
//! one that holds doubles need not read every number alike, so a number that
//! is not the same for both is refused, judged on the file's own text for it:
//! a negative zero, a whole number above 2^53 − 1, and a number whose
//! RFC 8785 form does not denote exactly the value written.

use crate::canonical;

/// 2^53 − 1, the largest whole number every reader holds exactly.
const MAX_WHOLE: u64 = (1 << 53) - 1;

/// A decimal number as a value: its digits with no zero at either end, and the
/// power of ten the last of them stands at. Zero has no digit.
#[derive(PartialEq, Eq)]
struct Decimal {
    digits: String,
    exponent: i64,
}

/// `None` when the exponent is too large to hold, which no double is near.
fn decimal(text: &str) -> Option<Decimal> {
    let text = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (text, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = format!("{whole}{fraction}");
    let digits = all.trim_start_matches('0').trim_end_matches('0');
    if digits.is_empty() {
        return Some(Decimal {
            digits: String::new(),
            exponent: 0,
        });
    }
    let dropped = all.len() - all.trim_end_matches('0').len();
    let stated = match exponent {
        None => 0,
        Some(e) => e.strip_prefix('+').unwrap_or(e).parse::<i64>().ok()?,
    };
    let exponent = stated
        .checked_sub(fraction.len() as i64)?
        .checked_add(dropped as i64)?;
    Some(Decimal {
        digits: digits.to_string(),
        exponent,
    })
}

/// Why this JSON number is refused, if it is.
pub fn refused(text: &str) -> Option<&'static str> {
    const INEXACT: &str = "RFC 8785 does not write exactly this value";
    let Some(value) = decimal(text) else {
        return Some(INEXACT);
    };
    if value.digits.is_empty() {
        return text.starts_with('-').then_some("it is a negative zero");
    }
    if value.exponent >= 0 {
        let places = value.digits.len() as i64 + value.exponent;
        let above = places > 16
            || format!("{}{}", value.digits, "0".repeat(value.exponent as usize))
                .parse::<u64>()
                .is_ok_and(|n| n > MAX_WHOLE);
        if above {
            return Some("it is a whole number above 2^53 - 1");
        }
    }
    // Rust reads a decimal as the double nearest it, a tie going to the even one.
    let nearest: f64 = text.parse().ok()?;
    if !nearest.is_finite() {
        return Some(INEXACT);
    }
    (decimal(&canonical::js_number(nearest)) != Some(value)).then_some(INEXACT)
}

/// The first number in this JSON text that is refused, and why. The text is
/// taken to be JSON: what is not a string is looked through for numbers.
pub fn first_refused(json: &[u8]) -> Option<(String, &'static str)> {
    let mut i = 0;
    while i < json.len() {
        match json[i] {
            b'"' => {
                i += 1;
                while i < json.len() && json[i] != b'"' {
                    i += if json[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                while i < json.len()
                    && matches!(json[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    i += 1;
                }
                let text = String::from_utf8_lossy(&json[start..i]);
                if let Some(why) = refused(&text) {
                    return Some((text.into_owned(), why));
                }
            }
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_every_reader_reads_alike_is_taken() {
        for text in [
            "0",
            "0.0",
            "0e5",
            "1",
            "-1",
            "1.0",
            "0.1",
            "-0.1",
            "1e-7",
            "1E+2",
            "100e-2",
            "9007199254740991",
            "-9007199254740991",
            "9007199254740991.0",
            "900719925474099.1e1",
            "1.5",
            "3.141592653589793",
            "5e-324",
            "0.000001",
            "123456789012345680000e-5",
        ] {
            assert_eq!(refused(text), None, "{text}");
        }
    }

    #[test]
    fn pms_refuses_three_kinds_of_number() {
        for text in ["-0", "-0.0", "-0e0", "-0.000E+7", "-0e99999999999999999999"] {
            assert_eq!(refused(text), Some("it is a negative zero"), "{text}");
        }
        for text in [
            "9007199254740992",
            "-9007199254740992",
            "9007199254740993",
            "1e21",
            "1e16",
            "90071992547409920e-1",
            "9007199254740992.0",
            "18446744073709551616",
            "1e400",
            "1.7976931348623157e308",
        ] {
            assert_eq!(
                refused(text),
                Some("it is a whole number above 2^53 - 1"),
                "{text}"
            );
        }
        for text in [
            "1.00000000000000000001",
            "1e-400",
            "0.1000000000000000055511151231257827",
            "3.1415926535897932",
            "1.5e99999999999999999999",
            "1.5e-99999999999999999999",
            "2.5e-324",
        ] {
            assert_eq!(
                refused(text),
                Some("RFC 8785 does not write exactly this value"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_number_is_found_wherever_the_manifest_holds_it_and_not_in_a_string() {
        let fine = br#"{"a":"-0 and 1e400","b\"":[1,2.5,{"c":-3}],"d":"\\","e":9007199254740991}"#;
        assert_eq!(first_refused(fine), None);
        let nested = br#"{"settingsSchema":{"limit":{"default":-0.0}},"a":"x"}"#;
        assert_eq!(
            first_refused(nested),
            Some(("-0.0".into(), "it is a negative zero"))
        );
        let after_a_string = br#"{"a":"\\","b":[1, 1e21 ]}"#;
        assert_eq!(
            first_refused(after_a_string).map(|(text, _)| text),
            Some("1e21".into())
        );
    }
}

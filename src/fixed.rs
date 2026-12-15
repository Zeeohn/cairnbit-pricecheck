//! Fixed-point numbers for USD values, prices and percentages. No floats.
//!
//! CoinGecko sends prices as decimal strings (or JSON numbers) such as `"142.3171"`,
//! `"0.000012345"` or `"1015673598.8964500245561938"`. They are parsed digit by digit into
//! a `u128` with 18 decimal places, so a price never passes through `f64`.

use std::fmt;

/// Number of decimal places kept.
pub const DECIMALS: u32 = 18;
/// `10^DECIMALS`.
pub const SCALE: u128 = 1_000_000_000_000_000_000;

/// A non-negative decimal with 18 places. Used for USD prices and USD values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Fixed(pub u128);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a non-negative decimal: {}", self.0)
    }
}

impl Fixed {
    pub const ZERO: Self = Self(0);

    /// Whole units, for policy constants such as "$100,000,000".
    #[must_use]
    pub const fn from_int(n: u64) -> Self {
        Self(n as u128 * SCALE)
    }

    /// Parse `"123.45"`, `"0.000001"`, `"1e-7"`, `"2.5E3"`. Extra decimals beyond 18 are
    /// truncated. Negative numbers, NaN, infinity and junk are refused.
    ///
    /// # Errors
    /// `ParseError` if the text is not a non-negative decimal or does not fit.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let err = || ParseError(text.chars().take(40).collect());
        let t = text.trim();
        let (mantissa, exp) = match t.find(['e', 'E']) {
            Some(i) => {
                let e: i32 = t[i + 1..].parse().map_err(|_| err())?;
                (&t[..i], e)
            }
            None => (t, 0),
        };
        let mantissa = mantissa.strip_prefix('+').unwrap_or(mantissa);
        let (int_part, frac_part) = match mantissa.split_once('.') {
            Some((a, b)) => (a, b),
            None => (mantissa, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return Err(err());
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(err());
        }
        if !(-60..=40).contains(&exp) {
            return Err(err());
        }
        // All digits as one integer string, with the decimal point moved by the exponent.
        let digits: String = format!("{int_part}{frac_part}");
        // Position of the decimal point, counted from the left of `digits`.
        let point = i64::try_from(int_part.len()).map_err(|_| err())? + i64::from(exp);
        let mut value: u128 = 0;
        // Walk the digits that land at or above 10^-18.
        for (i, b) in digits.bytes().enumerate() {
            let pos = i64::try_from(i).map_err(|_| err())?; // digit i has weight 10^(point - 1 - i)
            let weight = point - 1 - pos; // power of ten
            if weight < -i64::from(DECIMALS) {
                break;
            }
            let d = u128::from(b - b'0');
            let shift = u32::try_from(weight + i64::from(DECIMALS)).map_err(|_| err())?;
            let term = d
                .checked_mul(10u128.checked_pow(shift).ok_or_else(err)?)
                .ok_or_else(err)?;
            value = value.checked_add(term).ok_or_else(err)?;
        }
        Ok(Self(value))
    }

    /// Parse a JSON value that is a string or a number. `null` and anything else is `None`.
    #[must_use]
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        match v {
            serde_json::Value::String(s) => Self::parse(s).ok(),
            serde_json::Value::Number(n) => Self::parse(&n.to_string()).ok(),
            _ => None,
        }
    }

    /// `amount` base units of a token with `decimals`, at `self` USD per whole token.
    #[must_use]
    pub fn value_of(self, amount: u64, decimals: u8) -> Option<Self> {
        let unit = 10u128.checked_pow(u32::from(decimals))?;
        let a = u128::from(amount);
        // (a / unit) * price + (a % unit) * price / unit, to keep the product in range.
        let whole = (a / unit).checked_mul(self.0)?;
        let part = (a % unit).checked_mul(self.0)? / unit;
        Some(Self(whole.checked_add(part)?))
    }

    /// Basis points of a percentage given as a decimal (for example `"32.95"` is 3295 bps).
    #[must_use]
    pub fn percent_to_bps(self) -> u128 {
        self.0 / (SCALE / 100)
    }

    /// `part / whole` in basis points, rounded down. `None` if `whole` is zero.
    #[must_use]
    pub fn bps_of(part: Self, whole: Self) -> Option<u128> {
        if whole.0 == 0 {
            return None;
        }
        // part * 10_000 / whole, with u128 headroom for any realistic USD figure.
        part.0.checked_mul(10_000).map(|p| p / whole.0)
    }

    /// Show numbers of 1 or more with `max_frac` decimals (`142.31`), and smaller numbers
    /// with four significant digits (`0.00001234`).
    #[must_use]
    pub fn display(self, max_frac: u32) -> String {
        let int = self.0 / SCALE;
        let frac = self.0 % SCALE;
        let frac_str = format!("{frac:018}");
        if int > 0 {
            let keep = usize::try_from(max_frac.min(DECIMALS)).unwrap_or(2);
            let f = &frac_str[..keep];
            if f.is_empty() {
                format!("{int}")
            } else {
                format!("{int}.{f}")
            }
        } else {
            // Small numbers: keep four significant digits.
            let lead = frac_str.bytes().take_while(|b| *b == b'0').count();
            let end = (lead + 4).min(frac_str.len());
            let f = frac_str[..end].trim_end_matches('0');
            if f.is_empty() {
                "0".to_owned()
            } else {
                format!("0.{f}")
            }
        }
    }
}

impl fmt::Display for Fixed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display(2))
    }
}

/// Basis points as a percentage string, for example 345 as "3.45%".
#[must_use]
pub fn bps_str(bps: i128) -> String {
    let sign = if bps < 0 { "-" } else { "" };
    let a = bps.unsigned_abs();
    format!("{sign}{}.{:02}%", a / 100, a % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> u128 {
        Fixed::parse(s).map(|f| f.0).unwrap_or(u128::MAX)
    }

    #[test]
    fn parses_plain_and_scientific() {
        assert_eq!(p("1"), SCALE);
        assert_eq!(p("142.3171"), 142_317_100_000_000_000_000);
        assert_eq!(p("0.000012345"), 12_345_000_000_000);
        assert_eq!(p("1e-7"), 100_000_000_000);
        assert_eq!(p("2.5E3"), 2_500 * SCALE);
        assert_eq!(p(".5"), SCALE / 2);
        // Truncates past 18 places.
        assert_eq!(p("0.0000000000000000019"), 1);
        assert_eq!(
            p("1015673598.896450024556193850116628967"),
            1_015_673_598_896_450_024_556_193_850
        );
    }

    #[test]
    fn refuses_junk() {
        for bad in ["", "-1", "abc", "1.2.3", "NaN", "inf", "1e999", "0x10", "."] {
            assert!(Fixed::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn values_base_units() {
        // 1.5 SOL (9 decimals) at $142.
        let v = Fixed::from_int(142).value_of(1_500_000_000, 9);
        assert_eq!(v, Some(Fixed(213 * SCALE)));
        // 250 USDC (6 decimals) at $0.9998.
        let v = Fixed::parse("0.9998")
            .ok()
            .and_then(|f| f.value_of(250_000_000, 6));
        assert_eq!(v, Fixed::parse("249.95").ok());
    }

    #[test]
    fn bps_maths() {
        assert_eq!(Fixed::parse("32.9547").map(Fixed::percent_to_bps), Ok(3295));
        assert_eq!(
            Fixed::bps_of(Fixed::from_int(3), Fixed::from_int(100)),
            Some(300)
        );
        assert_eq!(Fixed::bps_of(Fixed::from_int(3), Fixed::ZERO), None);
        assert_eq!(bps_str(345), "3.45%");
        assert_eq!(bps_str(-7), "-0.07%");
    }

    #[test]
    fn displays() {
        assert_eq!(
            Fixed::parse("142.3171").map(|f| f.display(2)),
            Ok("142.31".to_owned())
        );
        assert_eq!(
            Fixed::parse("0.000012345").map(|f| f.display(2)),
            Ok("0.00001234".to_owned())
        );
        assert_eq!(Fixed::ZERO.display(2), "0");
    }
}

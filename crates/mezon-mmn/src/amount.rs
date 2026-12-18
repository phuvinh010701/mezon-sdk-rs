//! Token amounts in base units (10^-6 token). Integer/decimal-string arithmetic only, no floats.

use std::fmt;
use std::str::FromStr;

use crate::error::{Error, Result};

/// Number of decimals of the native MMN token.
///
/// ```
/// assert_eq!(mezon_mmn::DECIMALS, 6);
/// ```
pub const DECIMALS: u32 = 6;

const SCALE: u128 = 10_u128.pow(DECIMALS);

/// An amount of tokens stored as base units (`whole * 10^6`).
///
/// ```
/// use mezon_mmn::TokenAmount;
///
/// let a = TokenAmount::from_whole(5);
/// assert_eq!(a.base_units(), 5_000_000);
/// assert_eq!(a.to_base_units_string(), "5000000");
///
/// let b: TokenAmount = "1.25".parse()?;
/// assert_eq!(b.base_units(), 1_250_000);
/// assert_eq!(b.to_string(), "1.25");
/// # Ok::<(), mezon_mmn::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TokenAmount(u128);

impl TokenAmount {
    /// Zero tokens.
    ///
    /// ```
    /// assert!(mezon_mmn::TokenAmount::ZERO.is_zero());
    /// ```
    pub const ZERO: Self = Self(0);

    /// Builds an amount from whole tokens. Cannot overflow: `u64::MAX * 10^6` fits in `u128`.
    ///
    /// ```
    /// let max = mezon_mmn::TokenAmount::from_whole(u64::MAX);
    /// assert_eq!(max.base_units(), u128::from(u64::MAX) * 1_000_000);
    /// ```
    #[must_use]
    pub fn from_whole(whole: u64) -> Self {
        Self(u128::from(whole) * SCALE)
    }

    /// Builds an amount from whole tokens given as `u128`; `None` on overflow.
    ///
    /// ```
    /// use mezon_mmn::TokenAmount;
    /// assert!(TokenAmount::checked_from_whole(u128::MAX).is_none());
    /// assert_eq!(TokenAmount::checked_from_whole(2).map(TokenAmount::base_units), Some(2_000_000));
    /// ```
    #[must_use]
    pub fn checked_from_whole(whole: u128) -> Option<Self> {
        whole.checked_mul(SCALE).map(Self)
    }

    /// Wraps a raw base-unit count.
    ///
    /// ```
    /// assert_eq!(mezon_mmn::TokenAmount::from_base_units(1).to_string(), "0.000001");
    /// ```
    #[must_use]
    pub const fn from_base_units(units: u128) -> Self {
        Self(units)
    }

    /// The base-unit count.
    ///
    /// ```
    /// assert_eq!(mezon_mmn::TokenAmount::from_whole(1).base_units(), 1_000_000);
    /// ```
    #[must_use]
    pub const fn base_units(self) -> u128 {
        self.0
    }

    /// Whether the amount is zero.
    ///
    /// ```
    /// assert!(!mezon_mmn::TokenAmount::from_whole(1).is_zero());
    /// ```
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// The decimal base-unit string that goes into `TxMsg.amount`.
    ///
    /// ```
    /// assert_eq!(mezon_mmn::TokenAmount::from_whole(7).to_base_units_string(), "7000000");
    /// ```
    #[must_use]
    pub fn to_base_units_string(self) -> String {
        self.0.to_string()
    }
}

impl From<u64> for TokenAmount {
    fn from(whole: u64) -> Self {
        Self::from_whole(whole)
    }
}

fn parse_digits(s: &str) -> Result<u128> {
    if s.is_empty() {
        return Err(Error::InvalidAmount("missing digits"));
    }
    s.bytes().try_fold(0_u128, |acc, c| {
        if !c.is_ascii_digit() {
            return Err(Error::InvalidAmount(
                "only ascii digits and one '.' allowed",
            ));
        }
        acc.checked_mul(10)
            .and_then(|v| v.checked_add(u128::from(c - b'0')))
            .ok_or(Error::InvalidAmount("amount too large"))
    })
}

/// Parses a non-negative decimal token amount such as `"12"` or `"0.000001"` (at most 6 decimals).
impl FromStr for TokenAmount {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        let (whole, frac) = match s.split_once('.') {
            Some((w, f)) => (w, Some(f)),
            None => (s, None),
        };
        let whole = parse_digits(whole)?;
        let frac_units = match frac {
            None => 0,
            Some(f) => {
                let digits = u32::try_from(f.len())
                    .map_err(|_| Error::InvalidAmount("too many decimals"))?;
                if digits > DECIMALS {
                    return Err(Error::InvalidAmount("at most 6 decimals"));
                }
                // digits <= 6, so the multiplication cannot overflow.
                parse_digits(f)? * 10_u128.pow(DECIMALS - digits)
            }
        };
        whole
            .checked_mul(SCALE)
            .and_then(|w| w.checked_add(frac_units))
            .map(Self)
            .ok_or(Error::InvalidAmount("amount too large"))
    }
}

/// Formats as a decimal token amount without trailing zeros (`"1.5"`, `"3"`).
impl fmt::Display for TokenAmount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0 / SCALE;
        let frac = self.0 % SCALE;
        if frac == 0 {
            return write!(f, "{whole}");
        }
        let frac = format!("{frac:06}");
        write!(f, "{whole}.{}", frac.trim_end_matches('0'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rejects_malformed() {
        for bad in [
            "",
            ".",
            "1.",
            ".5",
            "-1",
            "+1",
            "1.2.3",
            "1e6",
            " 1",
            "1.0000001",
            "0x10",
        ] {
            assert!(bad.parse::<TokenAmount>().is_err(), "{bad:?} should fail");
        }
        let too_big = format!("{}", u128::MAX);
        assert!(too_big.parse::<TokenAmount>().is_err());
    }

    #[test]
    fn display_and_parse() {
        assert_eq!("0.000001".parse::<TokenAmount>().unwrap().base_units(), 1);
        assert_eq!("10.100".parse::<TokenAmount>().unwrap().to_string(), "10.1");
        assert_eq!(TokenAmount::ZERO.to_string(), "0");
    }
}

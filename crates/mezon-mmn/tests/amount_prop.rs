#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Property tests: amount scaling never overflows or loses precision.

use mezon_mmn::TokenAmount;
use proptest::prelude::*;

proptest! {
    #[test]
    fn whole_scaling_is_exact(w in any::<u64>()) {
        let a = TokenAmount::from_whole(w);
        prop_assert_eq!(a.base_units(), u128::from(w) * 1_000_000);
        prop_assert_eq!(a.to_base_units_string(), format!("{w}000000"));
        prop_assert_eq!(a.to_string().parse::<TokenAmount>().unwrap(), a);
    }

    #[test]
    fn display_parse_roundtrip(units in any::<u128>()) {
        let a = TokenAmount::from_base_units(units);
        let text = a.to_string();
        // Every representable amount roundtrips exactly through its decimal text.
        prop_assert_eq!(text.parse::<TokenAmount>().unwrap(), a);
    }

    #[test]
    fn decimal_parse_matches_integer_math(w in 0_u64..u64::MAX, f in 0_u32..1_000_000) {
        let a: TokenAmount = format!("{w}.{f:06}").parse().unwrap();
        prop_assert_eq!(a.base_units(), u128::from(w) * 1_000_000 + u128::from(f));
    }

    #[test]
    fn checked_from_whole_never_panics(w in any::<u128>()) {
        let r = TokenAmount::checked_from_whole(w);
        prop_assert_eq!(r.is_some(), w.checked_mul(1_000_000).is_some());
    }

    #[test]
    fn arbitrary_strings_never_panic(s in "\\PC{0,64}") {
        let _ = s.parse::<TokenAmount>();
    }

    #[test]
    fn huge_digit_strings_are_rejected(s in "[1-9][0-9]{39,60}") {
        prop_assert!(s.parse::<TokenAmount>().is_err());
    }
}

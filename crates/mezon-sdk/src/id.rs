//! Strongly typed identifiers. The wire type is `int64` for every id.
//!
//! JSON endpoints may render ids as numbers or decimal strings (proto3 JSON mapping);
//! deserialisation accepts both, serialisation uses the decimal-string form.

use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(pub i64);

        impl $name {
            /// The raw wire value.
            #[must_use]
            pub const fn get(self) -> i64 {
                self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl From<i64> for $name {
            fn from(v: i64) -> Self {
                Self(v)
            }
        }

        impl From<$name> for i64 {
            fn from(v: $name) -> i64 {
                v.0
            }
        }

        impl std::str::FromStr for $name {
            type Err = std::num::ParseIntError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                s.trim().parse::<i64>().map(Self)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                d.deserialize_any(IdVisitor).map(Self)
            }
        }
    };
}

id_type!(
    /// A clan (server) id.
    ClanId
);
id_type!(
    /// A channel id (text, thread, DM or group).
    ChannelId
);
id_type!(
    /// A user id. Bots are users: the client id is a `UserId`.
    UserId
);
id_type!(
    /// A message id.
    MessageId
);

struct IdVisitor;

impl Visitor<'_> for IdVisitor {
    type Value = i64;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an integer id or a decimal string")
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<i64, E> {
        Ok(v)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<i64, E> {
        i64::try_from(v).map_err(|_| E::custom("id out of i64 range"))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<i64, E> {
        if v.is_empty() {
            return Ok(0); // proto3 JSON default for an unset int64 in some gateways
        }
        v.trim()
            .parse()
            .map_err(|_| E::custom(format!("invalid id string {v:?}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_number_and_string() {
        let a: ChannelId = serde_json::from_str("123").unwrap();
        let b: ChannelId = serde_json::from_str("\"123\"").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.get(), 123);
    }

    #[test]
    fn serialises_as_string_and_keeps_precision() {
        let id = UserId(9_007_199_254_740_993); // > 2^53, would corrupt as a JS number
        let s = serde_json::to_string(&id).unwrap();
        assert_eq!(s, "\"9007199254740993\"");
        assert_eq!(serde_json::from_str::<UserId>(&s).unwrap(), id);
    }

    #[test]
    fn rejects_garbage_and_overflow() {
        assert!(serde_json::from_str::<ClanId>("\"abc\"").is_err());
        assert!(serde_json::from_str::<ClanId>("18446744073709551615").is_err());
        assert!(serde_json::from_str::<ClanId>("1.5").is_err());
    }

    #[test]
    fn debug_is_distinguishable() {
        assert_eq!(format!("{:?}", MessageId(7)), "MessageId(7)");
        assert_eq!(MessageId(7).to_string(), "7");
    }
}

//! MMN addresses: `base58(sha256(user_id))`, 32 bytes, Bitcoin alphabet, no checksum.

use std::fmt;
use std::str::FromStr;

use sha2::{Digest as _, Sha256};

use crate::error::{Error, Result};

/// A validated MMN address (base58 encoding of exactly 32 bytes).
///
/// ```
/// use mezon_mmn::Address;
///
/// let addr = Address::from_user_id("3767478432163172990")?;
/// assert_eq!(addr.as_str(), "DqrAfFo3yDQJhKuUo948RG4XfygHJPEe4UhcXxHF8hS2");
/// assert_eq!(Address::parse(addr.as_str())?, addr);
/// # Ok::<(), mezon_mmn::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address(String);

impl Address {
    /// Derives the address of a Mezon user from its decimal id string.
    ///
    /// ```
    /// let addr = mezon_mmn::Address::from_user_id("1840000000000000001")?;
    /// assert_eq!(addr.as_str(), "26HygD6JrNGpAjKGLrb5x6nhFdctrgXgDzEk1HZcNCSw");
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn from_user_id(user_id: &str) -> Result<Self> {
        if user_id.is_empty() {
            return Err(Error::InvalidInput("user id must not be empty"));
        }
        Ok(Self(
            bs58::encode(Sha256::digest(user_id.as_bytes())).into_string(),
        ))
    }

    /// Encodes 32 raw bytes (for example an Ed25519 public key) as an address.
    ///
    /// ```
    /// let addr = mezon_mmn::Address::from_bytes(&[0_u8; 32]);
    /// assert_eq!(addr.as_str(), "11111111111111111111111111111111");
    /// ```
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self(bs58::encode(bytes).into_string())
    }

    /// Validates a base58 address string.
    ///
    /// ```
    /// assert!(mezon_mmn::Address::parse("8BH3ZXoAptWYbAc69221kKDrrPzvc4RaJ248qdbTs6k5").is_ok());
    /// assert!(mezon_mmn::Address::parse("abc").is_err());
    /// ```
    pub fn parse(s: &str) -> Result<Self> {
        let raw = bs58::decode(s)
            .into_vec()
            .map_err(|_| Error::InvalidAddress("not valid base58"))?;
        if raw.len() != 32 {
            return Err(Error::InvalidAddress("must decode to 32 bytes"));
        }
        Ok(Self(s.to_owned()))
    }

    /// The base58 text.
    ///
    /// ```
    /// let addr = mezon_mmn::Address::from_bytes(&[0_u8; 32]);
    /// assert_eq!(addr.as_str().len(), 32);
    /// ```
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Address {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for Address {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_user_id_and_wrong_length() {
        assert!(matches!(
            Address::from_user_id(""),
            Err(Error::InvalidInput(_))
        ));
        // base58 "1111" decodes to 4 zero bytes.
        assert!(matches!(
            Address::parse("1111"),
            Err(Error::InvalidAddress(_))
        ));
        assert!(matches!(
            Address::parse("0OIl"),
            Err(Error::InvalidAddress(_))
        ));
    }
}

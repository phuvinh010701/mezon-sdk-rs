//! Ephemeral Ed25519 key pairs. The secret never leaves this type except through
//! [`EphemeralKeyPair::private_key_hex`], which returns a [`SecretString`].

use std::fmt;

use ed25519_dalek::{Signer as _, SigningKey};
use secrecy::{ExposeSecret as _, ExposeSecretMut as _, SecretBox, SecretString};

use crate::error::{Error, Result};

/// RFC 8410 PKCS#8 v1 prefix for an Ed25519 private key (followed by the 32-byte seed).
const PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/// A short-lived Ed25519 key used to sign MMN transactions.
///
/// The ZK service binds its public key to the user's address; the server then accepts
/// signatures made with it. The signing key is zeroized on drop and `Debug` shows only
/// the public key.
///
/// ```
/// use mezon_mmn::EphemeralKeyPair;
///
/// let key = EphemeralKeyPair::generate()?;
/// assert_eq!(key.public_key_bytes().len(), 32);
/// assert!(!format!("{key:?}").contains(key.private_key_hex().expose_secret()));
/// # use secrecy::ExposeSecret as _;
/// # Ok::<(), mezon_mmn::Error>(())
/// ```
pub struct EphemeralKeyPair {
    signing: SigningKey,
    public_b58: String,
}

impl EphemeralKeyPair {
    /// Generates a fresh key from 32 bytes of OS randomness.
    ///
    /// ```
    /// let a = mezon_mmn::EphemeralKeyPair::generate()?;
    /// let b = mezon_mmn::EphemeralKeyPair::generate()?;
    /// assert_ne!(a.public_key(), b.public_key());
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn generate() -> Result<Self> {
        let mut seed = SecretBox::new(Box::new([0_u8; 32]));
        getrandom::fill(seed.expose_secret_mut()).map_err(Error::KeyGeneration)?;
        Ok(Self::from_seed(&seed))
    }

    /// Builds a key from a 32-byte seed (deterministic; use for tests or imports).
    ///
    /// ```
    /// use secrecy::SecretBox;
    /// let seed = SecretBox::new(Box::new([7_u8; 32]));
    /// let key = mezon_mmn::EphemeralKeyPair::from_seed(&seed);
    /// assert_eq!(key.public_key().len(), 44);
    /// ```
    pub fn from_seed(seed: &SecretBox<[u8; 32]>) -> Self {
        let signing = SigningKey::from_bytes(seed.expose_secret());
        let public_b58 = bs58::encode(signing.verifying_key().as_bytes()).into_string();
        Self {
            signing,
            public_b58,
        }
    }

    /// Imports a key from the hex private-key form of the upstream SDKs.
    ///
    /// Accepts a bare 32-byte seed or a PKCS#8-style blob; as upstream, only the last 32
    /// bytes are used (this also accepts the upstream `300b` length-byte variant).
    ///
    /// ```
    /// use secrecy::ExposeSecret as _;
    /// let key = mezon_mmn::EphemeralKeyPair::generate()?;
    /// let again = mezon_mmn::EphemeralKeyPair::from_private_key_hex(key.private_key_hex().expose_secret())?;
    /// assert_eq!(key.public_key(), again.public_key());
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn from_private_key_hex(hex: &str) -> Result<Self> {
        let raw = SecretBox::new(Box::new(
            crate::hex::decode(hex).ok_or(Error::InvalidInput("private key is not valid hex"))?,
        ));
        let bytes = raw.expose_secret();
        let start = bytes
            .len()
            .checked_sub(32)
            .ok_or(Error::InvalidInput("private key is shorter than 32 bytes"))?;
        let mut seed = SecretBox::new(Box::new([0_u8; 32]));
        seed.expose_secret_mut().copy_from_slice(&bytes[start..]);
        Ok(Self::from_seed(&seed))
    }

    /// The base58-encoded public key (sent to the ZK service as `ephemeral_pk`).
    ///
    /// ```
    /// let key = mezon_mmn::EphemeralKeyPair::generate()?;
    /// assert!(mezon_mmn::Address::parse(key.public_key()).is_ok());
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn public_key(&self) -> &str {
        &self.public_b58
    }

    /// The raw 32-byte public key.
    ///
    /// ```
    /// let key = mezon_mmn::EphemeralKeyPair::generate()?;
    /// assert_eq!(key.public_key_bytes().len(), 32);
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }

    /// The private key as hex of the RFC 8410 PKCS#8 encoding (`302e0201003005...` + seed).
    ///
    /// Upstream SDKs emit a malformed `300b` length byte here; the wire is unaffected because
    /// the blob never leaves the client.
    ///
    /// ```
    /// use secrecy::ExposeSecret as _;
    /// let key = mezon_mmn::EphemeralKeyPair::generate()?;
    /// assert!(key.private_key_hex().expose_secret().starts_with("302e020100300506032b657004220420"));
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn private_key_hex(&self) -> SecretString {
        let mut der = SecretBox::new(Box::new([0_u8; 48]));
        let buf = der.expose_secret_mut();
        buf[..16].copy_from_slice(&PKCS8_PREFIX);
        buf[16..].copy_from_slice(self.signing.as_bytes());
        SecretString::from(crate::hex::encode(der.expose_secret()))
    }

    /// Signs `message` with pure Ed25519 (RFC 8032) and returns the 64-byte signature.
    ///
    /// ```
    /// let key = mezon_mmn::EphemeralKeyPair::generate()?;
    /// assert_eq!(key.sign(b"hello").len(), 64);
    /// # Ok::<(), mezon_mmn::Error>(())
    /// ```
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing.sign(message).to_bytes()
    }
}

impl fmt::Debug for EphemeralKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EphemeralKeyPair")
            .field("public_key", &self.public_b58)
            .field("signing_key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_hex() {
        assert!(EphemeralKeyPair::from_private_key_hex("zz").is_err());
        assert!(EphemeralKeyPair::from_private_key_hex("00ff").is_err());
    }
}

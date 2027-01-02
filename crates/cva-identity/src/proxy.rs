//! What shows that a request came through the proxy.

use {
    std::{
        error::Error,
        fmt::{self, Debug, Display, Formatter},
    },
    subtle::ConstantTimeEq as _,
};

/// A secret that only the proxy and the server know. The proxy sends it in a header with each
/// request. Nothing else shows that headers which are not signed, such as the groups of a
/// user, are the proxy's and not made up.
#[derive(Clone, Eq, PartialEq)]
pub struct ProxySecret(Vec<u8>);

/// A secret for the proxy is too short to be one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TooShort;

impl Display for TooShort {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let bytes = ProxySecret::MIN_BYTES;
        write!(f, "the secret of the proxy has to have at least {bytes} bytes")
    }
}

impl Error for TooShort {}

impl ProxySecret {
    /// The fewest bytes that a secret can have. Whoever can guess it can make up groups. 32
    /// random bytes are 43 characters in Base64, so a secret that is made that way fits.
    pub const MIN_BYTES: usize = 32;

    /// Takes a secret from the configuration. It should be random.
    pub fn new(secret: &str) -> Result<Self, TooShort> {
        if secret.len() < Self::MIN_BYTES {
            return Err(TooShort);
        }
        Ok(Self(secret.as_bytes().to_vec()))
    }

    /// Whether `given` is the secret. How long this takes does not tell how much of it is right.
    pub(crate) fn is(&self, given: &str) -> bool {
        self.0.ct_eq(given.as_bytes()).into()
    }
}

// So that it does not end up in a log.
impl Debug for ProxySecret {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("ProxySecret(..)")
    }
}

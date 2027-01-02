//! The public keys of a login server.

use {
    crate::{ALGORITHMS, Refusal},
    base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD},
    jsonwebtoken::{
        Algorithm, AlgorithmFamily, DecodingKey,
        jwk::{AlgorithmParameters, EllipticCurve, Jwk, KeyOperations, PublicKeyUse},
    },
    serde_json::Value,
    std::{
        error::Error,
        fmt::{self, Debug, Display, Formatter},
        str::FromStr as _,
    },
};

/// The keys that a login server signs its tokens with, as it publishes them.
#[derive(Clone, Default)]
pub struct Keys {
    keys: Vec<Key>,

    /// How many more the set had.
    left_out: usize,
}

#[derive(Clone)]
struct Key {
    /// What tokens call it (`kid`).
    id: Option<String>,
    kind: Kind,

    /// The only way to sign that it is for, if it says so.
    algorithm: Option<Algorithm>,
    key: DecodingKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Rsa,
    P256,
    P384,
    Ed25519,
}

/// The sizes of RSA keys that signatures are checked with. Smaller ones can be broken.
const MIN_RSA_BITS: usize = 2048;
const MAX_RSA_BITS: usize = 8192;

/// A number of an RSA key as it has to be written: without zeros in front, and without `=` at the
/// end. RFC 7518, section 6.3.1.1, says that some write the first, and AWS-LC takes neither. With
/// it, how many bits the number has. `None` if it is not a number in Base64.
fn canonical(number: &str) -> Option<(String, usize)> {
    let bytes = URL_SAFE_NO_PAD.decode(number.trim_end_matches('=')).ok()?;
    let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
    let used = &bytes[zeros..];
    let bits = (used.len() * 8).saturating_sub(used.first()?.leading_zeros() as usize);
    Some((URL_SAFE_NO_PAD.encode(used), bits))
}

/// What was given as a key set is not one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotAKeySet;

impl Display for NotAKeySet {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("this is not a set of keys (JWKS): it has to be JSON with a list \"keys\"")
    }
}

impl Error for NotAKeySet {}

impl Keys {
    /// Reads a key set (JWKS, RFC 7517), which is what a login server has at its `jwks_uri`.
    ///
    /// Keys that cannot check a signature here are left out, as a set can have keys for other
    /// uses and of kinds that come later: those for encryption, shared secrets, curves that are
    /// not supported, RSA keys with fewer than 2048 bits, and whatever else does not read as a
    /// key. So the result can be empty.
    pub fn from_jwks(json: &[u8]) -> Result<Self, NotAKeySet> {
        let set: Value = serde_json::from_slice(json).map_err(|_| NotAKeySet)?;
        let all = set.get("keys").and_then(Value::as_array).ok_or(NotAKeySet)?;
        let keys: Vec<Key> = all.iter().filter_map(Key::new).collect();
        Ok(Self { left_out: all.len() - keys.len(), keys })
    }

    /// How many keys there are to check signatures with.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether there is no key, so that every token is refused.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// How many keys of the set were left out. That is normal for a set with keys for other
    /// uses, and worth a line in a log when no token is accepted.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// The keys that a token can be signed with that names `id` and is signed with
    /// `algorithm`. There is at least one. Without a name, it can be any key of the right kind.
    pub(crate) fn fitting(
        &self,
        id: Option<&str>,
        algorithm: Algorithm,
    ) -> Result<Vec<&DecodingKey>, Refusal> {
        let mut named = self.keys.iter().filter(|key| id.is_none() || key.id.as_deref() == id);
        let fitting = named.clone().filter(|key| key.fits(algorithm));
        let fitting: Vec<_> = fitting.map(|key| &key.key).collect();
        match (fitting.is_empty(), id) {
            (false, _) => Ok(fitting),
            // The key is there, and is for something else.
            (true, Some(_)) if named.next().is_some() => Err(Refusal::Algorithm),
            (true, _) => Err(Refusal::UnknownKey),
        }
    }
}

impl Debug for Keys {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.keys.iter().map(|key| (&key.id, key.kind))).finish()
    }
}

impl Key {
    /// Reads one key of a set, if it is one to check signatures with.
    fn new(key: &Value) -> Option<Self> {
        let mut jwk: Jwk = serde_json::from_value(key.clone()).ok()?;
        let mut rsa_bits = 0;
        if let AlgorithmParameters::RSA(key) = &mut jwk.algorithm {
            (key.n, rsa_bits) = canonical(&key.n)?;
            (key.e, _) = canonical(&key.e)?;
        }
        let common = &jwk.common;
        if !matches!(common.public_key_use, None | Some(PublicKeyUse::Signature)) {
            return None;
        }
        if common.key_operations.as_ref().is_some_and(|all| !all.contains(&KeyOperations::Verify)) {
            return None;
        }
        // A key of another size would be kept, and then refuse every token as one with a
        // wrong signature.
        let has_bytes = |number: &str, bytes: usize| {
            URL_SAFE_NO_PAD.decode(number).is_ok_and(|number| number.len() == bytes)
        };
        let kind = match &jwk.algorithm {
            AlgorithmParameters::RSA(_) if (MIN_RSA_BITS..=MAX_RSA_BITS).contains(&rsa_bits) => {
                Kind::Rsa
            }
            AlgorithmParameters::EllipticCurve(key) => match key.curve {
                EllipticCurve::P256 if has_bytes(&key.x, 32) && has_bytes(&key.y, 32) => Kind::P256,
                EllipticCurve::P384 if has_bytes(&key.x, 48) && has_bytes(&key.y, 48) => Kind::P384,
                _ => return None,
            },
            AlgorithmParameters::OctetKeyPair(key)
                if key.curve == EllipticCurve::Ed25519 && has_bytes(&key.x, 32) =>
            {
                Kind::Ed25519
            }
            _ => return None,
        };
        let algorithm = match common.key_algorithm {
            Some(name) => Some(Algorithm::from_str(&name.to_string()).ok()?),
            None => None,
        };
        let key = Self {
            id: common.key_id.clone(),
            kind,
            algorithm,
            key: DecodingKey::from_jwk(&jwk).ok()?,
        };
        // One that says it is for something that it cannot do is of no use.
        ALGORITHMS.iter().any(|algorithm| key.fits(*algorithm)).then_some(key)
    }

    /// Whether a token that is signed with `algorithm` can be signed with this key.
    fn fits(&self, algorithm: Algorithm) -> bool {
        let is_possible = match self.kind {
            Kind::Rsa => algorithm.family() == AlgorithmFamily::Rsa,
            Kind::P256 => algorithm == Algorithm::ES256,
            Kind::P384 => algorithm == Algorithm::ES384,
            Kind::Ed25519 => algorithm == Algorithm::EdDSA,
        };
        is_possible && self.algorithm.is_none_or(|only| only == algorithm)
    }
}

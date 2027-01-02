//! Reading the claims of a token whose signature was checked.

use {
    crate::{Groups, Refusal, WhyUnknown, missing, sorted},
    serde_json::{Map, Value},
};

/// What a token says. Only what the login server signed is in here.
pub(crate) struct Claims(pub(crate) Map<String, Value>);

impl Claims {
    /// A claim that is a text.
    pub(crate) fn text(&self, claim: &str) -> Option<&str> {
        self.0.get(claim).and_then(Value::as_str)
    }

    /// A claim that is a time, in seconds since 1970. Some login servers write fractions.
    pub(crate) fn time(&self, claim: &str) -> Result<Option<u64>, Refusal> {
        let seconds = match self.0.get(claim) {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Number(number)) => number.as_u64().or_else(|| {
                // Below this, every whole number of seconds is exact, and no time that means
                // something is anywhere near it.
                let seconds = number.as_f64().filter(|seconds| (0.0..1e15).contains(seconds))?;
                Some(seconds as u64)
            }),
            Some(_) => None,
        };
        seconds.map(Some).ok_or_else(|| missing(claim))
    }

    /// Whether the token is for `audience`, and was asked for by it if it is for several.
    pub(crate) fn is_for(&self, audience: &str) -> bool {
        let is_one = |value: &Value| value.as_str() == Some(audience);
        let (is_for, is_only) = match self.0.get("aud") {
            Some(Value::Array(all)) => (all.iter().any(is_one), all.len() == 1),
            Some(one) => (is_one(one), true),
            None => (false, false),
        };
        // Who asked for the token. Otherwise, one that another application got for itself and
        // for this server would do.
        let asked = match self.0.get("azp") {
            Some(asked) => is_one(asked),
            None => is_only,
        };
        is_for && asked
    }

    /// The address, if it counts: the token says that it is verified, or its domain is one of
    /// `trusted`.
    pub(crate) fn email(&self, trusted: &[String]) -> Option<&str> {
        let email = self.text("email")?;
        let (name, domain) = email.rsplit_once('@')?;
        if name.is_empty() || domain.is_empty() {
            return None;
        }
        // Some login servers write this as a text.
        let is_verified = match self.0.get("email_verified") {
            Some(Value::Bool(is_verified)) => *is_verified,
            Some(Value::String(text)) => text == "true",
            _ => false,
        };
        let is_trusted = trusted.iter().any(|trusted| trusted.eq_ignore_ascii_case(domain));
        (is_verified || is_trusted).then_some(email)
    }

    /// The groups in `claim`, which is a list of names. Some login servers write a single name
    /// without a list, for somebody who is in one group.
    pub(crate) fn groups(&self, claim: &str) -> Result<Groups, Refusal> {
        match self.0.get(claim) {
            Some(Value::String(name)) => Ok(Groups::Known(sorted([name.as_str()].into_iter()))),
            Some(Value::Array(names)) => {
                let names: Option<Vec<_>> = names.iter().map(Value::as_str).collect();
                let names = names.ok_or_else(|| missing(claim))?;
                Ok(Groups::Known(sorted(names.into_iter())))
            }
            None | Some(Value::Null) if self.has_elsewhere(claim) => {
                Ok(Groups::Unknown(WhyUnknown::TooMany))
            }
            None | Some(Value::Null) => Ok(Groups::Known(Vec::new())),
            Some(_) => Err(missing(claim)),
        }
    }

    /// Whether the token says that `claim` has to be asked for somewhere else, which login
    /// servers do when it does not fit. OpenID Connect has `_claim_names` for that. Entra also
    /// has `hasgroups`, which is only there if the user is in groups that it left out.
    fn has_elsewhere(&self, claim: &str) -> bool {
        let names = self.0.get("_claim_names").and_then(Value::as_object);
        names.is_some_and(|names| names.contains_key(claim))
            || claim == "groups" && self.0.get("hasgroups") == Some(&Value::Bool(true))
    }
}

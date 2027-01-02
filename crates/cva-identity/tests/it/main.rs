//! Tests of checking tokens, with tokens that are signed here with keys that are made here.

use {
    aws_lc_rs::{
        encoding::AsDer as _,
        rsa::{KeyPair, KeySize},
        signature::{
            ECDSA_P256_SHA256_FIXED_SIGNING, ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair,
            Ed25519KeyPair,
        },
    },
    base64::{
        Engine as _,
        engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    },
    cva_identity::{
        BadOptions, Groups, GroupsFrom, Identity, Keys, Options, ProxySecret, Refusal, Request,
        WhyUnknown, check,
    },
    jsonwebtoken::{Algorithm, EncodingKey, crypto::sign, jwk::Jwk},
    serde_json::{Value, json},
    std::sync::LazyLock,
};

const ISSUER: &str = "https://login.example";
const AUDIENCE: &str = "cirtoverria-proxy";
const SECRET: &str = "a secret that only the proxy and the server know";

/// Some time, in seconds since 1970.
const NOW: u64 = 1_800_000_000;
const HOUR: u64 = 60 * 60;

/// Somebody who signs tokens, as a login server does.
struct Signer {
    key: EncodingKey,
    algorithm: Algorithm,
    id: &'static str,
}

impl Signer {
    /// Makes a new key for `algorithm`, which tokens and key sets call `id`.
    fn new(algorithm: Algorithm, id: &'static str) -> Self {
        let key = match algorithm {
            Algorithm::ES256 | Algorithm::ES384 => {
                let curve = match algorithm {
                    Algorithm::ES256 => &ECDSA_P256_SHA256_FIXED_SIGNING,
                    _ => &ECDSA_P384_SHA384_FIXED_SIGNING,
                };
                let pair = EcdsaKeyPair::generate(curve).unwrap();
                EncodingKey::from_ec_der(pair.to_pkcs8v1().unwrap().as_ref())
            }
            Algorithm::EdDSA => {
                let pair = Ed25519KeyPair::generate().unwrap();
                EncodingKey::from_ed_der(pair.to_pkcs8v1().unwrap().as_ref())
            }
            _ => {
                let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
                let wrapped = pair.as_der().unwrap();
                // The key is the last part of this (PKCS #8): a version, what kind of key it
                // is, and then the key itself (RFC 8017) in an octet string. For a key of
                // this size, what is before it is always this long.
                let (before, key) = wrapped.as_ref().split_at(26);
                assert_eq!(before[22..24], [0x04, 0x82]);
                EncodingKey::from_rsa_der(key)
            }
        };
        Self { key, algorithm, id }
    }

    /// The same key, for another way to sign with it.
    fn with(&self, algorithm: Algorithm) -> Self {
        Self { key: self.key.clone(), algorithm, id: self.id }
    }

    /// What the header of its tokens says. `changes` are as for [`claims`].
    fn header(&self, changes: Value) -> Value {
        let header = json!({ "alg": format!("{:?}", self.algorithm), "kid": self.id });
        changed(header, changes)
    }

    fn token(&self, claims: &Value) -> String {
        self.token_with(&self.header(json!({ "typ": "JWT" })), claims)
    }

    fn token_with(&self, header: &Value, claims: &Value) -> String {
        let encoded = |part: &Value| URL_SAFE_NO_PAD.encode(part.to_string());
        let signed = format!("{}.{}", encoded(header), encoded(claims));
        let signature = sign(signed.as_bytes(), &self.key, self.algorithm).unwrap();
        format!("{signed}.{signature}")
    }

    /// The public key, as a key set has it.
    fn public(&self) -> Value {
        let mut key = json!(Jwk::from_encoding_key(&self.key, self.algorithm).unwrap());
        key["kid"] = json!(self.id);
        key
    }
}

/// The login server. Making an RSA key takes a while, so there is one for all tests.
static LOGIN: LazyLock<Signer> = LazyLock::new(|| Signer::new(Algorithm::RS256, "rsa"));

fn keys(signers: &[&Signer]) -> Keys {
    let keys: Vec<_> = signers.iter().map(|signer| signer.public()).collect();
    Keys::from_jwks(json!({ "keys": keys }).to_string().as_bytes()).unwrap()
}

fn options() -> Options {
    Options::new(ISSUER, AUDIENCE)
}

/// What a token of the login server says, a minute into a session. `changes` replace claims or
/// add some, and take away those that are `null`.
fn claims(changes: Value) -> Value {
    let claims = json!({
        "iss": ISSUER,
        "aud": AUDIENCE,
        "sub": "user-1",
        "iat": NOW - 60,
        "exp": NOW + HOUR,
        "name": "Ada",
    });
    changed(claims, changes)
}

fn changed(mut object: Value, changes: Value) -> Value {
    for (name, value) in changes.as_object().unwrap() {
        match value {
            Value::Null => drop(object.as_object_mut().unwrap().remove(name)),
            value => object[name] = value.clone(),
        }
    }
    object
}

fn request(token: &str) -> Request<'_> {
    Request { token, proxy_secret: None, proxy_groups: None }
}

/// Checks a token of the login server with these claims, now.
fn checked(changes: Value, options: &Options) -> Result<Identity, Refusal> {
    let token = LOGIN.token(&claims(changes));
    check(&request(&token), &keys(&[&LOGIN]), options, NOW)
}

/// The text of a token with other claims, and the signature that it had.
fn with_body(token: &str, claims: &Value) -> String {
    let mut parts: Vec<_> = token.split('.').map(str::to_owned).collect();
    parts[1] = URL_SAFE_NO_PAD.encode(claims.to_string());
    parts.join(".")
}

#[test]
fn a_token_of_the_login_server_says_who_somebody_is() {
    let rsa = &*LOGIN;
    let others = [
        Signer::new(Algorithm::ES256, "p256"),
        Signer::new(Algorithm::ES384, "p384"),
        Signer::new(Algorithm::EdDSA, "ed"),
    ];
    let pss = rsa.with(Algorithm::PS384);
    let mut signers = vec![rsa, &pss];
    signers.extend(&others);
    // All of them are in the set, so the right one has to be found. The RSA key does not say
    // which way to sign it is for, so it is for all of them.
    let mut public: Vec<_> = [rsa, &others[0], &others[1], &others[2]].map(Signer::public).into();
    public[0].as_object_mut().unwrap().remove("alg");
    let keys = Keys::from_jwks(json!({ "keys": public }).to_string().as_bytes()).unwrap();
    let groups = json!({ "groups": ["b", "a", "b"], "auth_time": NOW - 2 * HOUR });
    for signer in signers {
        let token = signer.token(&claims(groups.clone()));
        let identity = check(&request(&token), &keys, &options(), NOW).unwrap();
        assert_eq!((identity.issuer.as_str(), identity.subject.as_str()), (ISSUER, "user-1"));
        assert_eq!(identity.name.as_deref(), Some("Ada"));
        assert_eq!(identity.groups, Groups::Known(vec!["a".into(), "b".into()]));
        assert!(identity.session_began < NOW && NOW < identity.session_ends);
        assert!(identity.signed_in.is_some_and(|time| time < identity.session_began));
        assert_eq!((identity.email, identity.domain), (None, None));
    }
}

#[test]
fn tokens_of_others_are_refused() {
    let keys = keys(&[&LOGIN]);
    let refused = |token: &str| {
        let refusal = check(&request(token), &keys, &options(), NOW).unwrap_err();
        // Signing in again would give the same.
        assert!(!refusal.is_sign_in_again(), "{refusal}");
        refusal
    };
    let good = LOGIN.token(&claims(json!({})));
    assert!(check(&request(&good), &keys, &options(), NOW).is_ok());

    // Somebody else made a key with the same name.
    let other = Signer::new(Algorithm::RS256, "rsa");
    assert_eq!(refused(&other.token(&claims(json!({})))), Refusal::Signature);
    // The claims are not those that were signed.
    let admin = with_body(&good, &claims(json!({ "sub": "admin" })));
    assert_eq!(refused(&admin), Refusal::Signature);
    // A key that the login server may have by now.
    let newer = Signer::new(Algorithm::RS256, "newer");
    let refusal = refused(&newer.token(&claims(json!({}))));
    assert!(refusal.may_need_new_keys(), "{refusal}");

    // A token that says that it is signed with a shared secret is not checked with a public
    // key as that secret, which everybody has.
    let modulus = LOGIN.public()["n"].as_str().unwrap().to_owned();
    let shared = Signer {
        key: EncodingKey::from_secret(modulus.as_bytes()).unwrap(),
        algorithm: Algorithm::HS256,
        id: "rsa",
    };
    assert_eq!(refused(&shared.token(&claims(json!({})))), Refusal::Algorithm);
    // Neither is one that says that it is not signed, or signed in a way that nobody knows.
    let body = good.split('.').nth(1).unwrap();
    for algorithm in ["none", "ES512", "rs256"] {
        let head = URL_SAFE_NO_PAD.encode(json!({ "alg": algorithm, "kid": "rsa" }).to_string());
        assert_eq!(refused(&format!("{head}.{body}.")), Refusal::Algorithm);
        let header = LOGIN.header(json!({ "alg": algorithm }));
        assert_eq!(refused(&LOGIN.token_with(&header, &claims(json!({})))), Refusal::Algorithm);
    }
    // A key is only for its own kind of signature, and for the way to sign that it names.
    let curve = Signer { id: "rsa", ..Signer::new(Algorithm::ES256, "") };
    assert_eq!(refused(&curve.token(&claims(json!({})))), Refusal::Algorithm);
    let pss = LOGIN.with(Algorithm::PS256);
    assert_eq!(refused(&pss.token(&claims(json!({})))), Refusal::Algorithm);
    // What the header says has to be understood is not, and neither is a header that is not
    // as it has to be.
    let odd_headers = [
        json!({ "crit": ["exp"] }),
        json!({ "crit": [] }),
        json!({ "b64": true }),
        json!({ "kid": 7 }),
        json!({ "alg": null }),
        json!({ "alg": 7 }),
    ];
    for odd in odd_headers {
        let token = LOGIN.token_with(&LOGIN.header(odd.clone()), &claims(json!({})));
        assert_eq!(refused(&token), Refusal::Malformed, "{odd}");
    }
    let mut says_nothing = LOGIN.header(json!({}));
    says_nothing["crit"] = Value::Null;
    assert_eq!(refused(&LOGIN.token_with(&says_nothing, &claims(json!({})))), Refusal::Malformed);
    // The login server signs other things with the same key, which say so or have what only
    // they have.
    for kind in [json!("at+jwt"), json!("application/logout+jwt"), json!(7)] {
        let header = LOGIN.header(json!({ "typ": kind }));
        assert_eq!(refused(&LOGIN.token_with(&header, &claims(json!({})))), Refusal::Kind);
    }
    let signed_out =
        json!({ "events": { "http://schemas.openid.net/event/backchannel-logout": {} } });
    assert_eq!(refused(&LOGIN.token(&claims(signed_out))), Refusal::Kind);
    for plain in [json!(null), json!("jwt"), json!("application/JWT")] {
        let header = LOGIN.header(json!({ "typ": plain }));
        let token = LOGIN.token_with(&header, &claims(json!({})));
        assert!(check(&request(&token), &keys, &options(), NOW).is_ok());
    }

    assert_eq!(refused(&LOGIN.token(&claims(json!({ "iss": "https://evil.example" })))), {
        Refusal::Issuer
    });
    for audience in [json!("another"), json!(["another"]), json!(null), json!(7)] {
        let token = LOGIN.token(&claims(json!({ "aud": audience })));
        assert_eq!(refused(&token), Refusal::Audience);
    }
    // One that another application asked for, for itself and for us.
    for asked in [json!("another"), json!(null)] {
        let both = json!({ "aud": [AUDIENCE, "another"], "azp": asked });
        assert_eq!(refused(&LOGIN.token(&claims(both))), Refusal::Audience);
    }
    let ours = json!({ "aud": ["another", AUDIENCE], "azp": AUDIENCE });
    assert!(checked(ours, &options()).is_ok());
    // Who asked for it counts for a single audience too, which some write as a list.
    let asked_by_another = json!({ "azp": "another" });
    assert_eq!(refused(&LOGIN.token(&claims(asked_by_another))), Refusal::Audience);
    assert!(checked(json!({ "aud": [AUDIENCE] }), &options()).is_ok());
}

#[test]
fn sessions_end() {
    let keys = keys(&[&LOGIN]);
    let mut options = options();
    options.proxy_secret = Some(ProxySecret::new(SECRET).unwrap());
    let token = LOGIN.token(&claims(json!({ "iat": NOW, "exp": NOW + HOUR })));
    let plain = request(&token);
    let from_proxy = Request { proxy_secret: Some(SECRET), ..plain };
    let at = |request: &Request<'_>, time: u64| check(request, &keys, &options, time);

    // The token expires long before the session.
    let (expired, over) = (NOW + HOUR + options.leeway, NOW + options.longest_session);
    assert!(expired < over);
    for request in [&plain, &from_proxy] {
        assert!(at(request, expired - 1).is_ok());
        assert_eq!(at(request, over), Err(Refusal::SessionOver));
    }
    // Only the proxy still has the session then. From anybody else, the token has leaked.
    assert_eq!(at(&plain, expired), Err(Refusal::Expired));
    assert_eq!(at(&plain, over - 1), Err(Refusal::Expired));
    let identity = at(&from_proxy, over - 1).unwrap();
    assert_eq!((identity.session_began, identity.session_ends), (NOW, over));
    // Each is told until when it is believed, which is what a page can warn its user of.
    assert_eq!(identity.good_until, over);
    let identity = at(&plain, NOW).unwrap();
    assert_eq!((identity.session_ends, identity.good_until), (over, expired));
    for refusal in [Refusal::Expired, Refusal::SessionOver] {
        assert!(refusal.is_sign_in_again() && !refusal.may_need_new_keys());
    }

    // A wrong secret is an error, and not the same as none.
    let guessed = Request { proxy_secret: Some(&SECRET[1..]), ..plain };
    assert_eq!(at(&guessed, NOW), Err(Refusal::ProxySecret));
    // Clocks can be apart, but not by much.
    assert!(at(&plain, NOW - options.leeway).is_ok());
    assert_eq!(at(&plain, NOW - options.leeway - 1), Err(Refusal::NotYet));
    let later = LOGIN.token(&claims(json!({ "nbf": NOW + HOUR })));
    assert_eq!(at(&request(&later), NOW), Err(Refusal::NotYet));
    // Whichever of the two times is later counts.
    let issued_later = LOGIN.token(&claims(json!({ "nbf": NOW - HOUR, "iat": NOW + HOUR })));
    assert_eq!(at(&request(&issued_later), NOW), Err(Refusal::NotYet));

    // The login server may have dropped the key of a token that has expired. Signing in again
    // helps then, which it does not for a key of a token that has not.
    let dropped = Signer::new(Algorithm::ES256, "dropped").token(&claims(json!({ "iat": NOW })));
    let dropped = Request { token: &dropped, ..from_proxy };
    assert_eq!(at(&dropped, expired - 1), Err(Refusal::UnknownKey));
    assert!(!Refusal::UnknownKey.is_sign_in_again_with_newest_keys());
    let refusal = at(&dropped, expired).unwrap_err();
    // The key may as well be one that the server does not have yet, so it fetches them first.
    assert!(refusal.may_need_new_keys() && !refusal.is_sign_in_again(), "{refusal}");
    assert!(refusal.is_sign_in_again_with_newest_keys(), "{refusal}");
    assert!(Refusal::Expired.is_sign_in_again_with_newest_keys());

    // Neither the token nor the secret is in what is written about a request.
    let written = format!("{from_proxy:?}");
    assert!(!written.contains(SECRET) && !written.contains(&token), "{written}");

    // A server without a secret does not take a header for one.
    options.proxy_secret = None;
    assert_eq!(check(&from_proxy, &keys, &options, expired), Err(Refusal::Expired));
    assert!(ProxySecret::new("short").is_err());
}

#[test]
fn times_have_to_be_there() {
    for claim in ["iat", "exp"] {
        for value in [json!(null), json!("soon"), json!(-5), json!(1e300)] {
            let refusal = checked(json!({ claim: value }), &options()).unwrap_err();
            assert_eq!(refusal, Refusal::Claim(claim.to_owned()));
        }
    }
    // Some login servers write them with fractions.
    let fractions = json!({ "iat": NOW as f64 - 0.5, "exp": (NOW + HOUR) as f64 + 0.5 });
    assert_eq!(checked(fractions, &options()).unwrap().session_began, NOW - 1);

    // When somebody typed their password is not needed to say who they are.
    let signed_in =
        |value: Value| checked(json!({ "auth_time": value }), &options()).unwrap().signed_in;
    assert_eq!(signed_in(json!(NOW - HOUR)), Some(NOW - HOUR));
    assert_eq!(signed_in(json!("yesterday")), None);
}

#[test]
fn groups_are_known_or_not() {
    let groups = |changes: Value| checked(changes, &options()).map(|identity| identity.groups);
    let none = Groups::Known(Vec::new());
    assert_eq!(groups(json!({})), Ok(none.clone()));
    assert_eq!(groups(json!({ "groups": [] })), Ok(none.clone()));
    // Too many to list is not the same as none.
    let too_many = Ok(Groups::Unknown(WhyUnknown::TooMany));
    assert_eq!(groups(json!({ "_claim_names": { "groups": "src1" } })), too_many);
    assert_eq!(groups(json!({ "hasgroups": true })), too_many);
    // What is said of another claim is not about this one.
    assert_eq!(groups(json!({ "_claim_names": { "roles": "src1" } })), Ok(none.clone()));
    // A single name is one group, whatever is in it.
    assert_eq!(groups(json!({ "groups": "a,b" })), Ok(Groups::Known(vec!["a,b".into()])));
    for odd in [json!(7), json!(["a", 1]), json!({ "a": true })] {
        assert_eq!(groups(json!({ "groups": odd })), Err(Refusal::Claim("groups".into())));
    }

    let mut options = options();
    options.groups = GroupsFrom::Token { claim: "roles".into() };
    let roles = json!({ "roles": ["designer"], "groups": ["a"], "hasgroups": true });
    let identity = checked(roles, &options).unwrap();
    assert_eq!(identity.groups, Groups::Known(vec!["designer".into()]));
    // Entra only says this of its groups.
    assert_eq!(checked(json!({ "hasgroups": true }), &options).unwrap().groups, none);
}

#[test]
fn groups_from_the_proxy_need_its_secret() {
    let keys = keys(&[&LOGIN]);
    let mut options = options();
    options.groups = GroupsFrom::Proxy;
    options.proxy_secret = Some(ProxySecret::new(SECRET).unwrap());
    let token = LOGIN.token(&claims(json!({ "groups": ["from-the-token"] })));
    let made_up = Request { proxy_groups: Some("admins"), ..request(&token) };
    let groups = |request: &Request<'_>, options: &Options| {
        check(request, &keys, options, NOW).map(|identity| identity.groups)
    };

    // Anybody can send a header.
    let unknown = Ok(Groups::Unknown(WhyUnknown::NotFromProxy));
    assert_eq!(groups(&made_up, &options), unknown);
    let from_proxy =
        Request { proxy_secret: Some(SECRET), proxy_groups: Some("b,, a ,b"), ..made_up };
    assert_eq!(groups(&from_proxy, &options), Ok(Groups::Known(vec!["a".into(), "b".into()])));
    // The proxy leaves the header out for somebody who is in no group.
    let in_none = Request { proxy_groups: None, ..from_proxy };
    assert_eq!(groups(&in_none, &options), Ok(Groups::Known(Vec::new())));

    // Where groups are in the token, the header says nothing, whoever sent it.
    options.groups = GroupsFrom::Token { claim: "groups".into() };
    for request in [&made_up, &from_proxy] {
        assert_eq!(groups(request, &options), Ok(Groups::Known(vec!["from-the-token".into()])));
    }
    assert_eq!(options.problem(), None);

    // Without a secret, nobody's groups would ever be known, so the server should not start.
    options.groups = GroupsFrom::Proxy;
    options.proxy_secret = None;
    assert_eq!(options.problem(), Some(BadOptions::GroupsWithoutSecret));
    assert_eq!(Options::new(ISSUER, "").problem(), Some(BadOptions::Empty));
}

#[test]
fn addresses_count_if_they_are_verified() {
    let mut options = options();
    let email = |changes: Value, options: &Options| checked(changes, options).unwrap().email;
    let ada = Some("ada@Example.com".to_owned());
    let address =
        |verified: Value| json!({ "email": "ada@Example.com", "email_verified": verified });
    for verified in [json!(true), json!("true")] {
        assert_eq!(email(address(verified), &options), ada);
    }
    for unverified in [json!(false), json!(null), json!("yes"), json!(1)] {
        assert_eq!(email(address(unverified), &options), None);
    }
    // The login server of a company can be believed for its own addresses.
    options.trusted_email_domains = vec!["example.com".into()];
    assert_eq!(email(address(json!(null)), &options), ada);
    for other in ["ada@example.com.evil.example", "example.com", "@example.com", "ada@"] {
        assert_eq!(email(json!({ "email": other }), &options), None, "{other}");
    }
    let google = checked(json!({ "hd": "example.com" }), &options).unwrap();
    assert_eq!(google.domain.as_deref(), Some("example.com"));
    // An empty name is none, so the next best is used.
    let unnamed = json!({ "name": "", "preferred_username": "ada" });
    assert_eq!(checked(unnamed, &options).unwrap().name.as_deref(), Some("ada"));
}

#[test]
fn the_subject_can_be_another_claim() {
    let mut options = options();
    options.subject_claim = "oid".into();
    let entra = json!({ "sub": "only-for-this-application", "oid": "the-same-everywhere" });
    assert_eq!(checked(entra, &options).unwrap().subject, "the-same-everywhere");
    assert_eq!(checked(json!({}), &options), Err(Refusal::Claim("oid".into())));
    // Nobody is the user without a name, or the one with a name that is not a text.
    for subject in [json!(null), json!(""), json!(17), json!("x".repeat(300))] {
        let refusal = checked(json!({ "oid": subject }), &options).unwrap_err();
        assert_eq!(refusal, Refusal::Claim("oid".into()));
    }
}

#[test]
fn key_sets_can_have_keys_that_are_of_no_use_here() {
    let curve = Signer::new(Algorithm::ES256, "p256");
    let mut for_encryption = LOGIN.public();
    for_encryption["use"] = json!("enc");
    for_encryption["kid"] = json!("enc");
    let mut for_signing = curve.public();
    for_signing["use"] = json!("sig");
    for_signing["key_ops"] = json!(["verify"]);
    let mut for_wrapping = LOGIN.public();
    for_wrapping["key_ops"] = json!(["wrapKey"]);
    // RSA with 1024 bits can be broken, and nothing checks signatures with more than 8192. The
    // others are not points on their curves.
    let short = URL_SAFE_NO_PAD.encode([0xff; 128]);
    let long = URL_SAFE_NO_PAD.encode([0xff; 1025]);
    let (x, y) = (curve.public()["x"].clone(), curve.public()["y"].clone());
    let set = json!({ "keys": [
        for_encryption,
        for_wrapping,
        { "kty": "RSA", "kid": "short", "n": short, "e": "AQAB" },
        { "kty": "RSA", "kid": "long", "n": long, "e": "AQAB" },
        { "kty": "EC", "kid": "no-point", "crv": "P-256", "x": "AA", "y": "AA" },
        { "kty": "EC", "kid": "other-curve", "crv": "P-384", "x": x, "y": y },
        { "kty": "OKP", "kid": "no-point", "crv": "Ed25519", "x": "AA" },
        { "kty": "OKP", "kid": "not-edwards", "crv": "P-256", "x": x },
        { "kty": "oct", "kid": "shared", "k": "c2VjcmV0" },
        { "kty": "EC", "kid": "p521", "crv": "P-521", "x": "AA", "y": "AA" },
        { "kty": "from-the-future", "kid": "new" },
        { "kty": "RSA", "kid": "half" },
        "not a key",
        for_signing,
        LOGIN.public(),
    ] });
    let in_set = set["keys"].as_array().unwrap().len();
    let keys = Keys::from_jwks(set.to_string().as_bytes()).unwrap();
    assert_eq!((keys.len(), keys.left_out()), (2, in_set - 2));
    for signer in [&*LOGIN, &curve] {
        let token = signer.token(&claims(json!({})));
        assert!(check(&request(&token), &keys, &options(), NOW).is_ok());
    }
    // A key that is for encryption does not check a signature, although it could.
    let token = Signer { id: "enc", ..LOGIN.with(Algorithm::RS256) }.token(&claims(json!({})));
    assert_eq!(check(&request(&token), &keys, &options(), NOW), Err(Refusal::UnknownKey));

    // Some write the numbers of an RSA key with a zero in front, or filled up at the end. That
    // is the same key.
    let written = |number: &Value, zeros: usize| {
        let mut bytes = vec![0; zeros];
        bytes.extend(URL_SAFE_NO_PAD.decode(number.as_str().unwrap()).unwrap());
        URL_SAFE.encode(bytes)
    };
    let mut padded = LOGIN.public();
    padded["n"] = json!(written(&padded["n"], 1));
    padded["e"] = json!(written(&padded["e"], 2));
    assert!(padded["e"].as_str().unwrap().ends_with('='));
    let keys = Keys::from_jwks(json!({ "keys": [padded] }).to_string().as_bytes()).unwrap();
    let token = LOGIN.token(&claims(json!({})));
    assert!(check(&request(&token), &keys, &options(), NOW).is_ok());

    for not_a_set in ["", "[]", "{}", r#"{"keys": {}}"#, "{\"keys\": ["] {
        assert!(Keys::from_jwks(not_a_set.as_bytes()).is_err(), "{not_a_set}");
    }
    assert!(Keys::from_jwks(br#"{"keys": []}"#).unwrap().is_empty());
}

/// A token does not have to say which key it is signed with, and several keys can have the
/// same name. Then it can be any of those that fit.
#[test]
fn tokens_without_the_name_of_a_key() {
    let unnamed = |signer: &Signer| {
        signer.token_with(&signer.header(json!({ "kid": null })), &claims(json!({})))
    };
    let check = |token: &str, keys: &Keys| check(&request(token), keys, &options(), NOW);
    let first = Signer::new(Algorithm::ES256, "first");
    let second = Signer::new(Algorithm::ES256, "second");
    let all = keys(&[&LOGIN, &first, &second]);
    for signer in [&*LOGIN, &first, &second] {
        assert!(check(&unnamed(signer), &all).is_ok());
    }
    // Nothing says which key it was, so it may be one that the login server has by now.
    let other = Signer::new(Algorithm::ES256, "other");
    let refusal = check(&unnamed(&other), &all).unwrap_err();
    assert!(refusal.may_need_new_keys() && !refusal.is_sign_in_again(), "{refusal}");
    assert_eq!(check(&unnamed(&LOGIN), &keys(&[&first])), Err(Refusal::UnknownKey));

    // Two keys with the same name, as while a login server changes its key.
    let newer = Signer { id: "first", ..Signer::new(Algorithm::ES256, "") };
    let same_name = keys(&[&first, &newer]);
    for signer in [&first, &newer] {
        assert!(check(&signer.token(&claims(json!({}))), &same_name).is_ok());
    }
    let another = Signer { id: "first", ..Signer::new(Algorithm::ES256, "") };
    assert_eq!(check(&another.token(&claims(json!({}))), &same_name), Err(Refusal::Signature));
}

/// A step of a fixed sequence of numbers that look random.
fn next(random: &mut u64) -> usize {
    *random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963);
    (*random >> 33) as usize
}

/// Damaged tokens and key sets are refused, and nothing panics.
#[test]
fn damaged_input() {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.=+/ ";
    let keys = keys(&[&LOGIN]);
    let token = LOGIN.token(&claims(json!({ "groups": ["a"] })));
    let refused = |token: &str| check(&request(token), &keys, &options(), NOW).is_err();
    assert!(!refused(&token));

    for end in 0..token.len() {
        assert!(refused(&token[..end]), "cut at {end}");
    }
    let mut random = 7;
    for at in 0..token.len() {
        let mut damaged = token.clone().into_bytes();
        let other = LETTERS[next(&mut random) % LETTERS.len()];
        if other == damaged[at] {
            continue;
        }
        damaged[at] = other;
        assert!(refused(&String::from_utf8(damaged).unwrap()), "another letter at {at}");
    }
    for odd in ["", ".", "..", "...", "a.b.c", "....", "\u{0}.\u{0}.\u{0}", "é.é.é"] {
        assert!(refused(odd), "{odd:?}");
    }
    let parts: Vec<_> = token.split('.').collect();
    assert!(refused(&format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[2])));
    assert!(refused(&format!("{}.{}.{}", parts[0], URL_SAFE_NO_PAD.encode("[1]"), parts[2])));

    let curve = Signer::new(Algorithm::ES384, "p384");
    let edwards = Signer::new(Algorithm::EdDSA, "ed");
    let set = json!({ "keys": [LOGIN.public(), curve.public(), edwards.public()] }).to_string();
    assert_eq!(Keys::from_jwks(set.as_bytes()).unwrap().len(), 3);
    for end in 0..set.len() {
        assert!(Keys::from_jwks(&set.as_bytes()[..end]).is_err(), "cut at {end}");
    }
    for at in 0..set.len() {
        let mut damaged = set.clone().into_bytes();
        damaged[at] = LETTERS[next(&mut random) % LETTERS.len()];
        // Whatever is left of the keys, none of them is a new one.
        if let Ok(keys) = Keys::from_jwks(&damaged) {
            assert!(keys.len() <= 3);
        }
    }
}

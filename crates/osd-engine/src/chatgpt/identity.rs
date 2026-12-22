//! Who signed in, as the ID token of the service says.

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How far the clocks of this Mac and of the service may be apart, in seconds.
const CLOCK_TOLERANCE: u64 = 60;

/// The person who signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// What the service knows them by.
    pub subject: String,
    /// The address of their account, for them to recognise it by.
    pub email: Option<String>,
}

/// What a token has to say to be about this sign-in.
#[derive(Debug, Clone, Copy)]
pub struct Expected<'a> {
    /// The service.
    pub issuer: &'a str,
    /// The name this app has there.
    pub client_id: &'a str,
    /// The word this attempt was started with.
    pub nonce: &'a str,
    /// The time, in seconds since 1970.
    pub now: u64,
}

/// Reads `token` when one of the service's `keys` signed it and it says what is `expected`.
///
/// # Errors
/// Returns what is wrong with it.
pub fn person(token: &str, keys: &Value, expected: Expected<'_>) -> Result<Person, &'static str> {
    let (signed, signature) = token.rsplit_once('.').ok_or("it is not a token")?;
    let (header, claims) = signed.split_once('.').ok_or("it is not a token")?;
    let (header, claims) = (json(header)?, json(claims)?);
    let signature = bytes(signature)?;
    if header["alg"] != "RS256" {
        return Err("it is signed in another way");
    }
    let key = keys["keys"].as_array().into_iter().flatten().find(|key| key["kid"] == header["kid"]);
    let key = key.ok_or("its key is not known")?;
    let part = |name: &str| bytes(key[name].as_str().unwrap_or_default());
    RsaPublicKeyComponents { n: part("n")?, e: part("e")? }
        .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
        .map_err(|_| "its signature is wrong")?;
    check(&claims, expected)?;
    let subject = claims["sub"].as_str().filter(|subject| !subject.is_empty());
    Ok(Person {
        subject: subject.ok_or("it names nobody")?.to_owned(),
        email: claims["email"].as_str().map(str::to_owned),
    })
}

fn check(claims: &Value, expected: Expected<'_>) -> Result<(), &'static str> {
    let is_for_this_app = match &claims["aud"] {
        Value::Array(names) if names.len() > 1 => {
            names.iter().any(|name| name == expected.client_id) && claims["azp"] == expected.client_id
        }
        Value::Array(names) => names.iter().any(|name| name == expected.client_id),
        name => name == expected.client_id,
    };
    if claims["iss"] != expected.issuer {
        Err("it is from somebody else")
    } else if !is_for_this_app {
        Err("it is for another app")
    } else if claims["nonce"] != expected.nonce {
        Err("it is of another sign-in")
    } else if claims["exp"].as_u64().unwrap_or_default() + CLOCK_TOLERANCE <= expected.now {
        Err("it has run out")
    } else {
        Ok(())
    }
}

fn bytes(text: &str) -> Result<Vec<u8>, &'static str> {
    URL_SAFE_NO_PAD.decode(text).map_err(|_| "it cannot be read")
}

fn json(part: &str) -> Result<Value, &'static str> {
    serde_json::from_slice(&bytes(part)?).map_err(|_| "it cannot be read")
}

#[cfg(test)]
pub(super) mod tests {
    use super::{Expected, Person, person};
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::rsa::KeySize;
    use aws_lc_rs::signature::{KeyPair, RSA_PKCS1_SHA256, RsaKeyPair};
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use serde_json::{Value, json};

    /// The key a pretended service signs with.
    pub struct Signer(RsaKeyPair);

    impl Signer {
        pub fn new() -> Self {
            Self(RsaKeyPair::generate(KeySize::Rsa2048).expect("a key"))
        }

        /// The keys the service shows, of which the second is this one.
        pub fn keys(&self) -> Value {
            // The two numbers of a key of 2048 bits always have the same places in its DER form.
            let public = self.0.public_key().as_ref();
            let (modulus, exponent) = (&public[9..265], &public[267..]);
            json!({ "keys": [
                { "kid": "old", "kty": "RSA", "n": "AQAB", "e": "AQAB" },
                { "kid": "new", "kty": "RSA", "n": URL_SAFE_NO_PAD.encode(modulus),
                  "e": URL_SAFE_NO_PAD.encode(exponent) },
            ] })
        }

        pub fn sign(&self, header: &Value, claims: &Value) -> String {
            let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
            let signed = format!("{}.{}", part(header), part(claims));
            let mut signature = vec![0; self.0.public_modulus_len()];
            self.0
                .sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut signature)
                .expect("a signature");
            format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
        }
    }

    const EXPECTED: Expected<'_> =
        Expected { issuer: "https://service", client_id: "oaiapp_1", nonce: "once", now: 1_000 };

    fn claims() -> Value {
        json!({ "iss": "https://service", "aud": "oaiapp_1", "nonce": "once", "exp": 1_300, "sub": "user_1",
            "email": "somebody@example.org" })
    }

    #[test]
    fn a_signed_token_of_this_sign_in_says_who_the_person_is() {
        let signer = Signer::new();
        let header = json!({ "alg": "RS256", "kid": "new" });
        let found = person(&signer.sign(&header, &claims()), &signer.keys(), EXPECTED);
        let expected =
            Person { subject: "user_1".to_owned(), email: Some("somebody@example.org".to_owned()) };
        assert_eq!(found, Ok(expected));
        let mut for_two = claims();
        for_two["aud"] = json!(["oaiapp_1", "https://api"]);
        assert!(person(&signer.sign(&header, &for_two), &signer.keys(), EXPECTED).is_err());
        for_two["azp"] = json!("oaiapp_1");
        assert!(person(&signer.sign(&header, &for_two), &signer.keys(), EXPECTED).is_ok());
    }

    #[test]
    fn a_token_about_anything_else_is_refused() {
        let signer = Signer::new();
        let header = json!({ "alg": "RS256", "kid": "new" });
        for (name, value, problem) in [
            ("iss", json!("https://elsewhere"), "it is from somebody else"),
            ("aud", json!("oaiapp_2"), "it is for another app"),
            ("aud", json!(["oaiapp_2"]), "it is for another app"),
            ("nonce", json!("twice"), "it is of another sign-in"),
            ("nonce", Value::Null, "it is of another sign-in"),
            ("exp", json!(900), "it has run out"),
            ("exp", Value::Null, "it has run out"),
            ("sub", json!(""), "it names nobody"),
        ] {
            let mut claims = claims();
            claims[name] = value;
            let token = signer.sign(&header, &claims);
            assert_eq!(person(&token, &signer.keys(), EXPECTED), Err(problem), "{name}");
        }
    }

    #[test]
    fn a_token_that_was_not_signed_by_the_service_is_refused() {
        let (signer, other) = (Signer::new(), Signer::new());
        let header = json!({ "alg": "RS256", "kid": "new" });
        let token = signer.sign(&header, &claims());
        assert_eq!(person(&token, &other.keys(), EXPECTED), Err("its signature is wrong"));
        let unknown = signer.sign(&json!({ "alg": "RS256", "kid": "third" }), &claims());
        assert_eq!(person(&unknown, &signer.keys(), EXPECTED), Err("its key is not known"));
        let unsigned = signer.sign(&json!({ "alg": "none", "kid": "new" }), &claims());
        assert_eq!(person(&unsigned, &signer.keys(), EXPECTED), Err("it is signed in another way"));
        for text in ["", "a", "a.b", "a.b.c", "é.é.é"] {
            assert!(person(text, &signer.keys(), EXPECTED).is_err(), "{text:?}");
        }
    }
}

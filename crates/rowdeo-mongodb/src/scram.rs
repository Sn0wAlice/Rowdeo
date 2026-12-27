//! SCRAM-SHA-256 (RFC 5802 and 7677): proves that both sides know the password, without sending it.

use std::num::NonZeroU32;

use aws_lc_rs::{
    constant_time::verify_slices_are_equal,
    digest,
    hmac::{self, HMAC_SHA256},
    pbkdf2::{self, PBKDF2_HMAC_SHA256},
    rand,
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use rowdeo_core::{Error, Result};

/// Fewer would make the password easy to guess for who listens; more would freeze the connection.
const ITERATIONS: std::ops::RangeInclusive<u32> = 4096..=10_000_000;

pub struct Scram {
    nonce: String,
    first: String,
}

/// What the client sends last, and the answer that only the true server can give.
pub struct Proof {
    pub message: String,
    signature: Vec<u8>,
}

impl Scram {
    pub fn new(user: &str) -> Result<Self> {
        let mut nonce = [0; 24];
        rand::fill(&mut nonce).map_err(|_| broken("no random numbers"))?;
        Ok(Self::with_nonce(user, BASE64.encode(nonce)))
    }

    fn with_nonce(user: &str, nonce: String) -> Self {
        let user = user.replace('=', "=3D").replace(',', "=2C");
        let first = format!("n={user},r={nonce}");
        Self { nonce, first }
    }

    pub fn first(&self) -> String {
        format!("n,,{}", self.first)
    }

    pub fn prove(&self, password: &str, answer: &str) -> Result<Proof> {
        let nonce = part(answer, "r=")?;
        if !nonce.starts_with(&self.nonce) || nonce.len() == self.nonce.len() {
            return Err(broken("the server answered to somebody else"));
        }
        let salt = decode(part(answer, "s=")?)?;
        let iterations = part(answer, "i=")?.parse().ok();
        let iterations = iterations.filter(|count| ITERATIONS.contains(count));
        let iterations = iterations.and_then(NonZeroU32::new);
        let iterations = iterations.ok_or_else(|| broken("this number of iterations is unsafe"))?;
        let password = stringprep::saslprep(password)
            .map_err(|_| broken("the password has characters that MongoDB does not accept"))?;

        let mut salted = [0; 32];
        pbkdf2::derive(
            PBKDF2_HMAC_SHA256,
            iterations,
            &salt,
            password.as_bytes(),
            &mut salted,
        );
        let client_key = sign(&salted, b"Client Key");
        let stored_key = digest::digest(&digest::SHA256, client_key.as_ref());
        let last = format!("c=biws,r={nonce}");
        let exchange = format!("{},{answer},{last}", self.first);
        let signature = sign(stored_key.as_ref(), exchange.as_bytes());
        let pairs = client_key.as_ref().iter().zip(signature.as_ref());
        let proof: Vec<_> = pairs.map(|(key, mask)| key ^ mask).collect();
        let server_key = sign(&salted, b"Server Key");
        Ok(Proof {
            message: format!("{last},p={}", BASE64.encode(proof)),
            signature: sign(server_key.as_ref(), exchange.as_bytes())
                .as_ref()
                .to_vec(),
        })
    }
}

impl Proof {
    pub fn check(&self, answer: &str) -> Result<()> {
        let signature = decode(part(answer, "v=")?)?;
        verify_slices_are_equal(&signature, &self.signature)
            .map_err(|_| broken("the server does not know the password"))
    }
}

fn sign(key: &[u8], text: &[u8]) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(HMAC_SHA256, key), text)
}

fn part<'a>(answer: &'a str, name: &str) -> Result<&'a str> {
    let found = answer.split(',').find_map(|part| part.strip_prefix(name));
    found.ok_or_else(|| broken("the answer of the server is not complete"))
}

fn decode(text: &str) -> Result<Vec<u8>> {
    BASE64
        .decode(text)
        .map_err(|_| broken("the answer of the server cannot be read"))
}

fn broken(why: &str) -> Error {
    Error::Connection(format!("authentication failed: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str =
        "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";

    /// The example of RFC 7677.
    #[test]
    fn proves_the_password_as_in_the_standard() {
        let scram = Scram::with_nonce("user", "rOprNGfwEbeRWgbNEkqO".into());
        let proof = scram.prove("pencil", ANSWER).unwrap();
        assert_eq!(
            proof.message,
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        let true_server = "v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=";
        assert!(proof.check(true_server).is_ok());
        assert!(proof.check(&true_server.replace("6r", "7r")).is_err());
        assert!(proof.check("e=other-error").is_err());
    }

    #[test]
    fn refuses_a_server_that_weakens_the_exchange() {
        let scram = Scram::with_nonce("user", "rOprNGfwEbeRWgbNEkqO".into());
        for answer in [
            ANSWER.replace("4096", "1"),
            ANSWER.replace("4096", "4000000000"),
            ANSWER.replace("r=rO", "r=xO"),
            "r=rOprNGfwEbeRWgbNEkqO,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096".into(),
            String::new(),
        ] {
            let refused = scram.prove("pencil", &answer);
            let error = refused.err().expect("a refusal").to_string();
            assert!(!error.contains("pencil"), "{error}");
        }
        assert_eq!(
            Scram::with_nonce("a=b,c", "x".into()).first(),
            "n,,n=a=3Db=2Cc,r=x"
        );
    }
}

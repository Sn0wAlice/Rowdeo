//! SCRAM (RFC 5802 and 7677): proves that both sides know the password, without sending it.

use std::num::NonZeroU32;

use aws_lc_rs::{constant_time::verify_slices_are_equal, digest, hmac, pbkdf2, rand};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use md5::{Digest, Md5};
use rowdeo_core::{Error, Result};

/// Fewer would make the password easy to guess for who listens; more would freeze the connection.
const ITERATIONS: std::ops::RangeInclusive<u32> = 4096..=10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hash {
    /// For the accounts made before MongoDB 4, which have nothing else.
    Sha1,
    Sha256,
}

pub struct Scram {
    hash: Hash,
    user: String,
    nonce: String,
    first: String,
}

/// What the client sends last, and the answer that only the true server can give.
pub struct Proof {
    pub message: String,
    signature: Vec<u8>,
}

impl Hash {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "SCRAM-SHA-1",
            Self::Sha256 => "SCRAM-SHA-256",
        }
    }

    fn derivation(self) -> pbkdf2::Algorithm {
        match self {
            Self::Sha1 => pbkdf2::PBKDF2_HMAC_SHA1,
            Self::Sha256 => pbkdf2::PBKDF2_HMAC_SHA256,
        }
    }

    fn digest(self) -> &'static digest::Algorithm {
        match self {
            Self::Sha1 => &digest::SHA1_FOR_LEGACY_USE_ONLY,
            Self::Sha256 => &digest::SHA256,
        }
    }

    fn sign(self, key: &[u8], text: &[u8]) -> hmac::Tag {
        let algorithm = match self {
            Self::Sha1 => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            Self::Sha256 => hmac::HMAC_SHA256,
        };
        hmac::sign(&hmac::Key::new(algorithm, key), text)
    }

    /// The password as the server knows it. The older way is one of MongoDB.
    fn prepare(self, user: &str, password: &str) -> Result<String> {
        match self {
            Self::Sha1 => {
                let digest = Md5::digest(format!("{user}:mongo:{password}"));
                Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
            }
            Self::Sha256 => stringprep::saslprep(password)
                .map(Into::into)
                .map_err(|_| broken("the password has characters that MongoDB does not accept")),
        }
    }
}

impl Scram {
    pub fn new(hash: Hash, user: &str) -> Result<Self> {
        let mut nonce = [0; 24];
        rand::fill(&mut nonce).map_err(|_| broken("no random numbers"))?;
        Ok(Self::with_nonce(hash, user, BASE64.encode(nonce)))
    }

    fn with_nonce(hash: Hash, user: &str, nonce: String) -> Self {
        let escaped = user.replace('=', "=3D").replace(',', "=2C");
        Self {
            hash,
            user: user.into(),
            first: format!("n={escaped},r={nonce}"),
            nonce,
        }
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
        let hash = self.hash;
        let password = hash.prepare(&self.user, password)?;

        let mut salted = vec![0; hash.digest().output_len()];
        pbkdf2::derive(
            hash.derivation(),
            iterations,
            &salt,
            password.as_bytes(),
            &mut salted,
        );
        let client_key = hash.sign(&salted, b"Client Key");
        let stored_key = digest::digest(hash.digest(), client_key.as_ref());
        let last = format!("c=biws,r={nonce}");
        let exchange = format!("{},{answer},{last}", self.first);
        let signature = hash.sign(stored_key.as_ref(), exchange.as_bytes());
        let pairs = client_key.as_ref().iter().zip(signature.as_ref());
        let proof: Vec<_> = pairs.map(|(key, mask)| key ^ mask).collect();
        let server_key = hash.sign(&salted, b"Server Key");
        Ok(Proof {
            message: format!("{last},p={}", BASE64.encode(proof)),
            signature: hash
                .sign(server_key.as_ref(), exchange.as_bytes())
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
        let scram = Scram::with_nonce(Hash::Sha256, "user", "rOprNGfwEbeRWgbNEkqO".into());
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

    /// The example of MongoDB's own specification.
    #[test]
    fn proves_the_password_of_an_old_account() {
        let nonce = "fyko+d2lbbFgONRv9qkxdawL";
        let scram = Scram::with_nonce(Hash::Sha1, "user", nonce.into());
        let answer = "r=fyko+d2lbbFgONRv9qkxdawLHo+Vgk7qvUOKUwuWLIWg4l/9SraGMHEE,s=rQ9ZY3MntBeuP3E1TDVC4w==,i=10000";
        let proof = scram.prove("pencil", answer).unwrap();
        assert_eq!(
            proof.message,
            "c=biws,r=fyko+d2lbbFgONRv9qkxdawLHo+Vgk7qvUOKUwuWLIWg4l/9SraGMHEE,p=MC2T8BvbmWRckDw8oWl5IVghwCY="
        );
        let true_server = "v=UMWeI25JD1yNYZRMpZ4VHvhZ9e0=";
        assert!(proof.check(true_server).is_ok());
        assert!(proof.check(&true_server.replace("UM", "VM")).is_err());
    }

    #[test]
    fn refuses_a_server_that_weakens_the_exchange() {
        let scram = Scram::with_nonce(Hash::Sha256, "user", "rOprNGfwEbeRWgbNEkqO".into());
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
            Scram::with_nonce(Hash::Sha256, "a=b,c", "x".into()).first(),
            "n,,n=a=3Db=2Cc,r=x"
        );
    }
}

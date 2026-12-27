//! The certificate that signs in, and its key: one PEM file, as MongoDB wants it.

use std::{num::NonZeroU32, sync::Arc};

use aws_lc_rs::{
    cipher::{
        AES_128, AES_256, Algorithm, DecryptionContext, PaddedBlockDecryptingKey, UnboundCipherKey,
    },
    iv::FixedLength,
    pbkdf2,
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use rowdeo_core::{Error, Result};
use rustls::{
    ClientConfig,
    crypto::aws_lc_rs::default_provider,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, pem::PemObject},
    sign::{CertifiedKey, SingleCertAndKey},
};

const BEGIN: &str = "-----BEGIN ENCRYPTED PRIVATE KEY-----";
const END: &str = "-----END ENCRYPTED PRIVATE KEY-----";

/// Has `config` show the certificate of this file to the server.
pub fn show(config: &mut ClientConfig, path: &str, passphrase: &str) -> Result<()> {
    let text = std::fs::read(path)
        .map_err(|error| wrong(&format!("its file cannot be read ({error})")))?;
    let chain: Vec<_> = CertificateDer::pem_slice_iter(&text)
        .collect::<Result<_, _>>()
        .map_err(|_| wrong("its file is not in PEM format"))?;
    if chain.is_empty() {
        return Err(wrong("its file has no certificate in PEM format"));
    }
    let key = key(&text, passphrase)?;
    let certified = CertifiedKey::from_der(chain, key, &default_provider())
        .map_err(|_| wrong("its key does not go with it, or is of an unknown kind"))?;
    config.client_auth_cert_resolver = Arc::new(SingleCertAndKey::from(certified));
    Ok(())
}

fn key(text: &[u8], passphrase: &str) -> Result<PrivateKeyDer<'static>> {
    let whole = String::from_utf8_lossy(text);
    let encrypted = whole
        .split_once(BEGIN)
        .and_then(|(_, rest)| rest.split_once(END));
    if let Some((encoded, _)) = encrypted {
        if passphrase.is_empty() {
            return Err(wrong(
                "its key needs a passphrase: type it as the password, and leave the user empty",
            ));
        }
        let encoded: String = encoded.split_whitespace().collect();
        let sealed = BASE64.decode(encoded).ok();
        let sealed = sealed.as_deref().and_then(Sealed::read).ok_or_else(|| {
            wrong("its key is encrypted in a way that Rowdeo does not know. Encrypt it again with openssl pkcs8 -topk8 -v2 aes256")
        })?;
        let key = sealed
            .open(passphrase)
            .ok_or_else(|| wrong("this passphrase does not open its key"))?;
        return Ok(PrivatePkcs8KeyDer::from(key).into());
    }
    if whole.contains("Proc-Type: 4,ENCRYPTED") {
        return Err(wrong(
            "its key is encrypted in an old way that protects little. Encrypt it again with openssl pkcs8 -topk8 -v2 aes256",
        ));
    }
    PrivateKeyDer::from_pem_slice(text)
        .map_err(|_| wrong("its file has no private key: put both in one PEM file"))
}

/// An encrypted key (RFC 5958), with a passphrase stretched by PBKDF2 and AES (RFC 8018): what
/// OpenSSL writes.
struct Sealed<'a> {
    stretch: pbkdf2::Algorithm,
    salt: &'a [u8],
    iterations: NonZeroU32,
    cipher: &'static Algorithm,
    length: usize,
    iv: [u8; 16],
    data: &'a [u8],
}

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 2;
const BYTES: u8 = 4;
const NAME: u8 = 6;

const PBES2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 5, 13];
const PBKDF2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 5, 12];
const HMAC_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 2, 9];
const AES_128_CBC: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 1, 2];
const AES_256_CBC: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 1, 42];

impl<'a> Sealed<'a> {
    fn read(mut der: &'a [u8]) -> Option<Self> {
        let whole = &mut take(&mut der, SEQUENCE)?;
        let how = &mut take(whole, SEQUENCE)?;
        let data = take(whole, BYTES)?;
        let known = take(how, NAME)? == PBES2;
        let how = &mut take(how, SEQUENCE)?;
        let stretch = &mut take(how, SEQUENCE)?;
        let cipher = &mut take(how, SEQUENCE)?;
        let known = known && take(stretch, NAME)? == PBKDF2;
        let stretch = &mut take(stretch, SEQUENCE)?;
        let salt = take(stretch, BYTES)?;
        let iterations = take(stretch, INTEGER)?;
        let iterations = iterations.iter().try_fold(0_u32, |sum, byte| {
            Some(sum.checked_mul(256)? + u32::from(*byte))
        })?;
        if stretch.first() == Some(&INTEGER) {
            // The length of the key, which the cipher tells too.
            take(stretch, INTEGER)?;
        }
        let stretch = match stretch.is_empty() {
            true => pbkdf2::PBKDF2_HMAC_SHA1,
            false if take(&mut take(stretch, SEQUENCE)?, NAME)? == HMAC_SHA256 => {
                pbkdf2::PBKDF2_HMAC_SHA256
            }
            false => return None,
        };
        let (algorithm, length) = match take(cipher, NAME)? {
            AES_128_CBC => (&AES_128, 16),
            AES_256_CBC => (&AES_256, 32),
            _ => return None,
        };
        known.then_some(Self {
            stretch,
            salt,
            iterations: NonZeroU32::new(iterations).filter(|count| count.get() <= 10_000_000)?,
            cipher: algorithm,
            length,
            iv: take(cipher, BYTES)?.try_into().ok()?,
            data,
        })
    }

    fn open(&self, passphrase: &str) -> Option<Vec<u8>> {
        let mut key = vec![0; self.length];
        let passphrase = passphrase.as_bytes();
        pbkdf2::derive(
            self.stretch,
            self.iterations,
            self.salt,
            passphrase,
            &mut key,
        );
        let key = UnboundCipherKey::new(self.cipher, &key).ok()?;
        let key = PaddedBlockDecryptingKey::cbc_pkcs7(key).ok()?;
        let mut data = self.data.to_vec();
        let iv = DecryptionContext::Iv128(FixedLength::from(self.iv));
        let opened = key.decrypt(&mut data, iv).ok()?;
        // One wrong passphrase in 256 seems to work.
        take(&mut &*opened, SEQUENCE)?;
        Some(opened.to_vec())
    }
}

/// The next value of `der`, when it is of this kind.
fn take<'a>(der: &mut &'a [u8], kind: u8) -> Option<&'a [u8]> {
    let (&[found, length], rest) = der.split_first_chunk()?;
    let (length, rest) = match length {
        0..=0x7f => (usize::from(length), rest),
        0x81 | 0x82 => {
            let (length, rest) = rest.split_at_checked(usize::from(length - 0x80))?;
            let add = |sum, byte: &u8| sum * 256 + usize::from(*byte);
            (length.iter().fold(0, add), rest)
        }
        _ => return None,
    };
    let (value, rest) = rest.split_at_checked(length)?;
    *der = rest;
    (found == kind).then_some(value)
}

fn wrong(why: &str) -> Error {
    Error::Connection(format!("The client certificate cannot be used: {why}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key made for this test only.
    const SEALED: &str = "MIH0MF8GCSqGSIb3DQEFDTBSMDEGCSqGSIb3DQEFDDAkBBDluFkNZKCaFWQQ6K9xXLoOAgIIADAMBggqhkiG9w0CCQUAMB0GCWCGSAFlAwQBKgQQJF4X76cpBbLr393QujCmlASBkCxephffGTkzo19+uC/cG+ts9E5dbUkcT7A6JGgvl6mc6tWGS9M3mArHXyku5SR9wjdFSCU220q5AcGJw5X8vlAwverOe7ClzTpCymlPvvzCCi1F0aSj/RNPTr4MpXizvt/GJ4Z3SEU86HUt527yROFqtntX8X+hXscBRG54mvAZnQ57wuAxfdDZB6Y2qssngg==";

    #[test]
    fn opens_a_key_only_with_its_passphrase() {
        let text = format!("{BEGIN}\n{SEALED}\n{END}\n");
        assert!(key(text.as_bytes(), "hunter2").is_ok());
        for passphrase in ["", "wrong-hunter2"] {
            let error = key(text.as_bytes(), passphrase).err().unwrap().to_string();
            assert!(!error.contains("hunter2"), "{error}");
        }
        for length in 0..60 {
            assert!(Sealed::read(&BASE64.decode(SEALED).unwrap()[..length]).is_none());
        }
    }
}

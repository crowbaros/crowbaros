// SPDX-License-Identifier: MIT

use crate::{Error, Error::Unauthorized, digest};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use crowbar_protocol::remote::{
    auth::{ExchangeProofClaims, ProofClaims, ProofHeader, PublicKey},
    decode,
};
use url::Url;

const CLOCK_SKEW: u64 = 60;

pub(super) struct Proof {
    pub(super) jkt: String,
    pub(super) replay: String,
    pub(super) expires_at: u64,
}

pub(super) fn verify(jwt: &str, method: &str, uri: &str, token: Option<&str>, now: u64) -> Result<Proof, Error> {
    if jwt.len() > 8192 {
        return Err(Unauthorized);
    }
    let (signed, signature) = jwt.rsplit_once('.').ok_or(Unauthorized)?;
    let (header, payload) = signed.split_once('.').ok_or(Unauthorized)?;
    let ProofHeader { jwk, .. } = decode(&unpack(header)?).map_err(|_| Unauthorized)?;
    let jkt = authenticate(&jwk, signed, &unpack(signature)?)?;

    let payload = unpack(payload)?;
    let (htm, htu, iat, jti) = if let Some(token) = token {
        let claims: ProofClaims = decode(&payload).map_err(|_| Unauthorized)?;
        if claims.ath != digest(token.as_bytes()) {
            return Err(Unauthorized);
        }
        (claims.htm, claims.htu, claims.iat, claims.jti)
    } else {
        let claims: ExchangeProofClaims = decode(&payload).map_err(|_| Unauthorized)?;
        (claims.htm, claims.htu, claims.iat, claims.jti)
    };
    if htm != method || !matches_uri(&htu, uri) || jti.trim().is_empty() {
        return Err(Unauthorized);
    }
    Ok(Proof {
        replay: digest(format!("{jkt}:{jti}").as_bytes()),
        jkt,
        expires_at: replay_deadline(iat, now).ok_or(Unauthorized)?,
    })
}

fn replay_deadline(iat: u64, now: u64) -> Option<u64> {
    if iat.abs_diff(now) > CLOCK_SKEW {
        return None;
    }
    iat.checked_add(CLOCK_SKEW + 1)
}

fn unpack(encoded: &str) -> Result<Vec<u8>, Error> {
    URL_SAFE_NO_PAD.decode(encoded).map_err(|_| Unauthorized)
}

fn authenticate(key: &PublicKey, signed: &str, signature: &[u8]) -> Result<String, Error> {
    let x = unpack(&key.x)?;
    let y = unpack(&key.y)?;
    if x.len() != 32 || y.len() != 32 || signature.len() != 64 {
        return Err(Unauthorized);
    }
    let point = [&[4][..], &x, &y].concat();
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
        .verify(signed.as_bytes(), signature)
        .map_err(|_| Unauthorized)?;
    let canonical = format!(r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#, key.x, key.y);
    Ok(digest(canonical.as_bytes()))
}

fn matches_uri(htu: &str, expected: &str) -> bool {
    let Some((scheme, target)) = htu.split_once("://") else {
        return false;
    };
    scheme.eq_ignore_ascii_case("https")
        && !target.starts_with('/')
        && !target.contains(['@', '\\', '?', '#'])
        && !target.bytes().any(|b| b.is_ascii_control() || b == b' ')
        && Url::parse(htu).is_ok_and(|url| url.as_str() == expected)
}

#[cfg(kani)]
mod proofs;
#[cfg(test)]
pub(crate) mod signing;
#[cfg(test)]
mod tests;

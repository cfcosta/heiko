//! RFC 9449 DPoP (Demonstrating Proof-of-Possession) ES256 (P-256) keypairs
//! and JWT proof generation for Google's OAuth 2.0 token endpoint.
//!
//! Google binds a Google AI Ultra refresh token to a fresh P-256 device key
//! generated per sign-in. Each token request (`authorization_code` or
//! `refresh_token`) carries a `DPoP` header containing a compact `dpop+jwt`
//! signed with ES256 (IEEE P1363 raw `R || S` encoding) and an embedded public
//! JWK containing only `{ kty, crv, x, y }`.

use std::fmt;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    rand::SystemRandom,
    signature::{
        ECDSA_P256_SHA256_FIXED,
        ECDSA_P256_SHA256_FIXED_SIGNING,
        EcdsaKeyPair,
        KeyPair,
        UnparsedPublicKey,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::GoogleError;

/// Public EC P-256 JWK fields embedded in a DPoP JWT header (RFC 9449 §4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicJwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
    pub y: String,
}

/// An EC P-256 keypair used to sign RFC 9449 DPoP proofs.
///
/// Stored as PKCS#8 DER bytes; `Debug` never prints private key material.
#[derive(Clone)]
pub struct DpopKey {
    pkcs8: Vec<u8>,
}

impl fmt::Debug for DpopKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DpopKey").finish_non_exhaustive()
    }
}

impl PartialEq for DpopKey {
    fn eq(&self, other: &Self) -> bool {
        self.pkcs8 == other.pkcs8
    }
}

impl Eq for DpopKey {}

impl DpopKey {
    /// Generates a fresh EC P-256 keypair using the OS CSPRNG.
    pub fn generate() -> Result<Self, GoogleError> {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            &rng,
        )
        .map_err(|_| {
            GoogleError::Dpop("could not generate P-256 keypair".into())
        })?;
        Ok(Self {
            pkcs8: doc.as_ref().to_vec(),
        })
    }

    /// Loads a keypair from base64url-encoded PKCS#8 DER bytes.
    pub fn from_pkcs8_b64(encoded: &str) -> Result<Self, GoogleError> {
        let pkcs8 = URL_SAFE_NO_PAD.decode(encoded).map_err(|error| {
            GoogleError::Dpop(format!("invalid DPoP key encoding: {error}"))
        })?;
        // Validate immediately so corrupt keys fail early.
        let _ = Self::load_pair(&pkcs8)?;
        Ok(Self { pkcs8 })
    }

    /// Encodes the PKCS#8 DER private key as URL-safe base64 (no padding)
    /// for storage in a `0600` credential file.
    pub fn to_pkcs8_b64(&self) -> String {
        URL_SAFE_NO_PAD.encode(&self.pkcs8)
    }

    fn load_pair(pkcs8: &[u8]) -> Result<EcdsaKeyPair, GoogleError> {
        let rng = SystemRandom::new();
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8, &rng)
            .map_err(|_| GoogleError::Dpop("invalid P-256 PKCS#8 key".into()))
    }

    /// Extracts the public JWK `{ kty: "EC", crv: "P-256", x, y }`.
    pub fn public_jwk(&self) -> Result<PublicJwk, GoogleError> {
        let pair = Self::load_pair(&self.pkcs8)?;
        let raw = pair.public_key().as_ref();
        // SEC1 uncompressed point on P-256: 0x04 || X (32 B) || Y (32 B).
        if raw.len() != 65 || raw[0] != 0x04 {
            return Err(GoogleError::Dpop(
                "unexpected P-256 public key encoding".into(),
            ));
        }
        Ok(PublicJwk {
            kty: "EC".into(),
            crv: "P-256".into(),
            x: URL_SAFE_NO_PAD.encode(&raw[1..33]),
            y: URL_SAFE_NO_PAD.encode(&raw[33..65]),
        })
    }

    /// Creates a signed RFC 9449 `dpop+jwt` compact JWS for `(htm, htu)`.
    pub fn proof(
        &self,
        htm: &str,
        htu: &str,
        jti: &str,
        iat_secs: i64,
        nonce: Option<&str>,
    ) -> Result<String, GoogleError> {
        let pair = Self::load_pair(&self.pkcs8)?;
        let jwk = self.public_jwk()?;
        let header = json!({
            "typ": "dpop+jwt",
            "alg": "ES256",
            "jwk": jwk,
        });
        let mut payload = json!({
            "jti": jti,
            "htm": htm,
            "htu": htu,
            "iat": iat_secs,
        });
        if let Some(nonce) = nonce {
            payload["nonce"] = json!(nonce);
        }
        let header_b64 = URL_SAFE_NO_PAD.encode(header.to_string().as_bytes());
        let payload_b64 =
            URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
        let signing_input = format!("{header_b64}.{payload_b64}");

        let rng = SystemRandom::new();
        let signature = pair
            .sign(&rng, signing_input.as_bytes())
            .map_err(|_| GoogleError::Dpop("ES256 signing failed".into()))?;
        let sig_b64 = URL_SAFE_NO_PAD.encode(signature.as_ref());
        Ok(format!("{signing_input}.{sig_b64}"))
    }
}

/// Decoded and cryptographically verified DPoP JWT (used by tests and mock
/// servers to validate proofs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedProof {
    pub jwk: PublicJwk,
    pub jti: String,
    pub htm: String,
    pub htu: String,
    pub iat: i64,
    pub nonce: Option<String>,
}

fn dpop_err(msg: impl Into<String>) -> GoogleError {
    GoogleError::Dpop(msg.into())
}

fn decode_b64(input: &str, label: &str) -> Result<Vec<u8>, GoogleError> {
    URL_SAFE_NO_PAD
        .decode(input)
        .map_err(|e| dpop_err(format!("bad {label}: {e}")))
}

fn decode_json_segment(
    b64: &str,
    label: &str,
) -> Result<serde_json::Value, GoogleError> {
    let bytes = decode_b64(b64, &format!("{label} base64"))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| dpop_err(format!("bad {label} JSON: {e}")))
}

fn require_str(
    obj: &serde_json::Value,
    key: &str,
) -> Result<String, GoogleError> {
    obj.get(key)
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .ok_or_else(|| dpop_err(format!("missing {key}")))
}

/// Parses and verifies an ES256 `dpop+jwt` against its embedded public JWK.
pub fn verify_proof(jwt: &str) -> Result<VerifiedProof, GoogleError> {
    let mut parts = jwt.split('.');
    let header_b64 =
        parts.next().ok_or_else(|| dpop_err("missing JWT header"))?;
    let payload_b64 = parts
        .next()
        .ok_or_else(|| dpop_err("missing JWT payload"))?;
    let sig_b64 = parts
        .next()
        .ok_or_else(|| dpop_err("missing JWT signature"))?;
    if parts.next().is_some() {
        return Err(dpop_err("unexpected extra JWT segment"));
    }

    let header = decode_json_segment(header_b64, "header")?;
    if header.get("typ").and_then(|v| v.as_str()) != Some("dpop+jwt") {
        return Err(dpop_err("typ must be dpop+jwt"));
    }
    if header.get("alg").and_then(|v| v.as_str()) != Some("ES256") {
        return Err(dpop_err("alg must be ES256"));
    }
    let jwk_val = header.get("jwk").ok_or_else(|| dpop_err("missing jwk"))?;
    let jwk_obj = jwk_val
        .as_object()
        .ok_or_else(|| dpop_err("jwk must be an object"))?;
    if jwk_obj.len() != 4 {
        return Err(dpop_err("jwk must contain only kty, crv, x, y"));
    }
    let jwk: PublicJwk = serde_json::from_value(jwk_val.clone())
        .map_err(|e| dpop_err(format!("invalid jwk: {e}")))?;
    if jwk.kty != "EC" || jwk.crv != "P-256" {
        return Err(dpop_err("jwk must be EC P-256"));
    }

    let x = decode_b64(&jwk.x, "jwk.x")?;
    let y = decode_b64(&jwk.y, "jwk.y")?;
    if x.len() != 32 || y.len() != 32 {
        return Err(dpop_err("P-256 coordinates must be 32 bytes"));
    }
    let mut sec1 = Vec::with_capacity(65);
    sec1.push(0x04);
    sec1.extend_from_slice(&x);
    sec1.extend_from_slice(&y);

    let sig = decode_b64(sig_b64, "signature base64")?;
    let signing_input = format!("{header_b64}.{payload_b64}");
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &sec1)
        .verify(signing_input.as_bytes(), &sig)
        .map_err(|_| dpop_err("invalid ES256 signature"))?;

    let payload = decode_json_segment(payload_b64, "payload")?;
    let jti = require_str(&payload, "jti")?;
    let htm = require_str(&payload, "htm")?;
    let htu = require_str(&payload, "htu")?;
    let iat = payload
        .get("iat")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| dpop_err("missing iat"))?;
    let nonce = payload
        .get("nonce")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);

    Ok(VerifiedProof {
        jwk,
        jti,
        htm,
        htu,
        iat,
        nonce,
    })
}

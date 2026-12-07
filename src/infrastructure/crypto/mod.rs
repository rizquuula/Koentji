//! Restricted Auth v3 JOSE profile. Parsing and context checks wrap josekit;
//! cryptographic primitives and fresh encryption randomness remain library-owned.

use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use josekit::jwe::{self, JweHeader, ECDH_ES_A256KW};
use josekit::jwk::Jwk;
use josekit::jws::{self, JwsHeader, ES256};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

pub const MAX_ENVELOPE_BYTES: usize = 32_768;
const MAX_HEADER_BYTES: usize = 4_096;
const MAX_JSON_DEPTH: usize = 16;
const MAX_JSON_NODES: usize = 1_024;

/// Intentionally omits input, key material and library diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CryptoError;

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Invalid cryptographic envelope.")
    }
}

impl std::error::Error for CryptoError {}

struct StrictJson<'a> {
    depth: usize,
    nodes: &'a mut usize,
}

impl<'de> DeserializeSeed<'de> for StrictJson<'_> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        if self.depth > MAX_JSON_DEPTH || *self.nodes >= MAX_JSON_NODES {
            return Err(de::Error::custom("JSON resource limit exceeded"));
        }
        *self.nodes += 1;
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for StrictJson<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bounded JSON without duplicate object members")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("Invalid number"))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_string()))
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(StrictJson {
            depth: self.depth + 1,
            nodes: self.nodes,
        })? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(de::Error::custom("Duplicate JSON member"));
            }
            let value = map.next_value_seed(StrictJson {
                depth: self.depth + 1,
                nodes: self.nodes,
            })?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}

pub fn parse_strict_json(input: &[u8]) -> Result<Value, CryptoError> {
    if input.is_empty() || input.len() > MAX_ENVELOPE_BYTES {
        return Err(CryptoError);
    }
    let mut deserializer = serde_json::Deserializer::from_slice(input);
    let mut nodes = 0;
    let value = StrictJson {
        depth: 0,
        nodes: &mut nodes,
    }
    .deserialize(&mut deserializer)
    .map_err(|_| CryptoError)?;
    deserializer.end().map_err(|_| CryptoError)?;
    Ok(value)
}

fn decode_segment(segment: &str) -> Result<Vec<u8>, CryptoError> {
    if segment.is_empty() || segment.len() > MAX_ENVELOPE_BYTES {
        return Err(CryptoError);
    }
    let bytes = URL_SAFE_NO_PAD.decode(segment).map_err(|_| CryptoError)?;
    if URL_SAFE_NO_PAD.encode(&bytes) != segment {
        return Err(CryptoError);
    }
    Ok(bytes)
}

fn compact_parts(token: &str, segments: usize) -> Result<Vec<&str>, CryptoError> {
    if token.len() > MAX_ENVELOPE_BYTES || !matches!(segments, 3 | 5) {
        return Err(CryptoError);
    }
    let parts: Vec<_> = token.split('.').collect();
    if parts.len() != segments {
        return Err(CryptoError);
    }
    for part in &parts {
        decode_segment(part)?;
    }
    if segments == 3 && decode_segment(parts[2])?.len() != 64 {
        return Err(CryptoError);
    }
    if segments == 5
        && (decode_segment(parts[1])?.len() != 40
            || decode_segment(parts[2])?.len() != 12
            || decode_segment(parts[4])?.len() != 16)
    {
        return Err(CryptoError);
    }
    Ok(parts)
}

/// Header fields remain untrusted until the corresponding cryptographic check.
pub fn protected_header(token: &str, segments: usize) -> Result<Value, CryptoError> {
    let parts = compact_parts(token, segments)?;
    let bytes = decode_segment(parts[0])?;
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(CryptoError);
    }
    let header = parse_strict_json(&bytes)?;
    if !header.is_object() {
        return Err(CryptoError);
    }
    Ok(header)
}

pub fn validate_public_jwk(public: &Value) -> Result<Jwk, CryptoError> {
    let map = public.as_object().ok_or(CryptoError)?;
    if map.len() != 4
        || public["kty"] != "EC"
        || public["crv"] != "P-256"
        || !["kty", "crv", "x", "y"]
            .iter()
            .all(|k| map.contains_key(*k))
    {
        return Err(CryptoError);
    }
    for coordinate in ["x", "y"] {
        let encoded = public[coordinate].as_str().ok_or(CryptoError)?;
        if decode_segment(encoded)?.len() != 32 {
            return Err(CryptoError);
        }
    }
    let jwk = Jwk::from_map(map.clone()).map_err(|_| CryptoError)?;
    // OpenSSL parses and validates the encoded EC public point.
    ES256.verifier_from_jwk(&jwk).map_err(|_| CryptoError)?;
    ECDH_ES_A256KW
        .encrypter_from_jwk(&jwk)
        .map_err(|_| CryptoError)?;
    Ok(jwk)
}

pub fn public_jwk(key: &Jwk) -> Result<Value, CryptoError> {
    let mut public = Map::new();
    for name in ["crv", "kty", "x", "y"] {
        public.insert(
            name.to_string(),
            key.parameter(name).ok_or(CryptoError)?.clone(),
        );
    }
    let public = Value::Object(public);
    validate_public_jwk(&public)?;
    Ok(public)
}

pub fn thumbprint(public: &Value) -> Result<String, CryptoError> {
    validate_public_jwk(public)?;
    // RFC 7638 requires only these four members, in lexicographic order.
    // Serialize strings individually so escaping is deterministic.
    let canonical = format!(
        "{{\"crv\":{},\"kty\":{},\"x\":{},\"y\":{}}}",
        public["crv"], public["kty"], public["x"], public["y"]
    );
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.as_bytes())))
}

fn validate_context(typ: &str, kid: &str) -> Result<(), CryptoError> {
    if typ.is_empty()
        || typ.len() > 64
        || kid.is_empty()
        || kid.len() > 128
        || !typ.bytes().all(|b| b.is_ascii_graphic())
        || !kid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
    {
        return Err(CryptoError);
    }
    Ok(())
}

fn check_header(token: &str, segments: usize, typ: &str, kid: &str) -> Result<(), CryptoError> {
    validate_context(typ, kid)?;
    let header = protected_header(token, segments)?;
    let map = header.as_object().ok_or(CryptoError)?;
    let allowed: &[&str] = if segments == 3 {
        &["alg", "typ", "kid"]
    } else {
        &["alg", "enc", "typ", "cty", "kid", "epk"]
    };
    if map.len() != allowed.len() || map.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(CryptoError);
    }
    if header["typ"] != typ || header["kid"] != kid {
        return Err(CryptoError);
    }
    if segments == 3 {
        if header["alg"] != "ES256" {
            return Err(CryptoError);
        }
    } else {
        if header["alg"] != "ECDH-ES+A256KW" || header["enc"] != "A256GCM" || header["cty"] != "JWT"
        {
            return Err(CryptoError);
        }
        validate_public_jwk(&header["epk"])?;
    }
    Ok(())
}

pub fn sign_jws(
    payload: &Value,
    private: &Jwk,
    typ: &str,
    kid: &str,
) -> Result<String, CryptoError> {
    validate_context(typ, kid)?;
    public_jwk(private)?;
    let payload = serde_json::to_vec(payload).map_err(|_| CryptoError)?;
    parse_strict_json(&payload)?;
    let signer = ES256.signer_from_jwk(private).map_err(|_| CryptoError)?;
    let mut header = JwsHeader::new();
    header.set_token_type(typ);
    header.set_key_id(kid);
    let token = jws::serialize_compact(&payload, &header, &signer).map_err(|_| CryptoError)?;
    check_header(&token, 3, typ, kid)?;
    Ok(token)
}

pub fn verify_jws(token: &str, public: &Value, typ: &str, kid: &str) -> Result<Value, CryptoError> {
    check_header(token, 3, typ, kid)?;
    let jwk = validate_public_jwk(public)?;
    let verifier = ES256.verifier_from_jwk(&jwk).map_err(|_| CryptoError)?;
    let (payload, _) = jws::deserialize_compact(token, &verifier).map_err(|_| CryptoError)?;
    parse_strict_json(&payload)
}

/// Exact JOSE signing bytes for an asynchronous external ES256 signer. This
/// serializes the existing profile; all cryptographic operations stay in the
/// provider and the JOSE verification library.
pub fn jws_signing_input(payload: &Value, typ: &str, kid: &str) -> Result<String, CryptoError> {
    validate_context(typ, kid)?;
    let payload = serde_json::to_vec(payload).map_err(|_| CryptoError)?;
    parse_strict_json(&payload)?;
    let header = serde_json::to_vec(&serde_json::json!({"alg":"ES256","typ":typ,"kid":kid}))
        .map_err(|_| CryptoError)?;
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header),
        URL_SAFE_NO_PAD.encode(payload)
    );
    if input.len() + 87 > MAX_ENVELOPE_BYTES {
        return Err(CryptoError);
    }
    Ok(input)
}

pub fn jws_from_raw_signature(
    input: &str,
    signature: &[u8],
    public: &Value,
    typ: &str,
    kid: &str,
) -> Result<String, CryptoError> {
    if signature.len() != 64 {
        return Err(CryptoError);
    }
    let token = format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature));
    verify_jws(&token, public, typ, kid)?;
    Ok(token)
}

pub fn encrypt_jwe(
    inner: &str,
    public: &Value,
    typ: &str,
    kid: &str,
) -> Result<String, CryptoError> {
    validate_context(typ, kid)?;
    compact_parts(inner, 3)?;
    let jwk = validate_public_jwk(public)?;
    let encrypter = ECDH_ES_A256KW
        .encrypter_from_jwk(&jwk)
        .map_err(|_| CryptoError)?;
    let mut header = JweHeader::new();
    header.set_content_encryption("A256GCM");
    header.set_content_type("JWT");
    header.set_token_type(typ);
    header.set_key_id(kid);
    let token =
        jwe::serialize_compact(inner.as_bytes(), &header, &encrypter).map_err(|_| CryptoError)?;
    check_header(&token, 5, typ, kid)?;
    Ok(token)
}

/// Decryption authenticates ciphertext only; the returned JWS must still be
/// verified against a previously trusted sender key before reading its claims.
pub fn decrypt_jwe(
    token: &str,
    private: &Jwk,
    typ: &str,
    kid: &str,
) -> Result<String, CryptoError> {
    check_header(token, 5, typ, kid)?;
    public_jwk(private)?;
    let decrypter = ECDH_ES_A256KW
        .decrypter_from_jwk(private)
        .map_err(|_| CryptoError)?;
    let (inner, _) = jwe::deserialize_compact(token, &decrypter).map_err(|_| CryptoError)?;
    let inner = String::from_utf8(inner).map_err(|_| CryptoError)?;
    compact_parts(&inner, 3)?;
    Ok(inner)
}

pub mod local_provider;
pub mod openbao_provider;

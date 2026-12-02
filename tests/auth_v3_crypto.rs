//! Positive and adversarial tests for the restricted Auth v3 JOSE profile.

#![cfg(feature = "ssr")]

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use josekit::jwk::{alg::ec::EcCurve, Jwk};
use josekit::jws::{self, JwsHeader, ES256};
use koentji::infrastructure::crypto::{
    decrypt_jwe, encrypt_jwe, parse_strict_json, protected_header, public_jwk, sign_jws,
    thumbprint, validate_public_jwk, verify_jws, MAX_ENVELOPE_BYTES,
};
use serde_json::{json, Value};

const JWS_TYPE: &str = "koentji-v3-test+jws";
const JWE_TYPE: &str = "koentji-v3-test+jwe";
const SIGN_KID: &str = "test-sign";
const ENC_KID: &str = "test-enc";

fn key() -> Jwk {
    Jwk::generate_ec_key(EcCurve::P256).expect("generate fixture key")
}

fn alter_segment(token: &str, index: usize) -> String {
    let mut parts: Vec<String> = token.split('.').map(String::from).collect();
    let mut bytes = URL_SAFE_NO_PAD.decode(&parts[index]).unwrap();
    bytes[0] ^= 1;
    parts[index] = URL_SAFE_NO_PAD.encode(bytes);
    parts.join(".")
}

fn replace_header(token: &str, header: &[u8]) -> String {
    let mut parts: Vec<String> = token.split('.').map(String::from).collect();
    parts[0] = URL_SAFE_NO_PAD.encode(header);
    parts.join(".")
}

#[test]
fn nested_signed_encrypted_round_trip_and_fresh_randomness() {
    let signing = key();
    let encryption = key();
    let payload = json!({"v":3,"operation":"auth","request_id":"fixture-request"});
    let signed = sign_jws(&payload, &signing, JWS_TYPE, SIGN_KID).unwrap();
    let recipient = public_jwk(&encryption).unwrap();
    let encrypted = encrypt_jwe(&signed, &recipient, JWE_TYPE, ENC_KID).unwrap();
    let second = encrypt_jwe(&signed, &recipient, JWE_TYPE, ENC_KID).unwrap();
    assert_ne!(
        encrypted, second,
        "each encryption needs fresh ephemeral material"
    );
    let inner = decrypt_jwe(&encrypted, &encryption, JWE_TYPE, ENC_KID).unwrap();
    assert_eq!(inner, signed);
    assert_eq!(
        verify_jws(&inner, &public_jwk(&signing).unwrap(), JWS_TYPE, SIGN_KID).unwrap(),
        payload
    );
    assert!(!encrypted.contains("fixture-request"));
    assert_eq!(
        protected_header(&encrypted, 5).unwrap()["alg"],
        "ECDH-ES+A256KW"
    );
}

#[test]
fn encryption_to_a_legitimate_recipient_does_not_authenticate_sender() {
    let trusted_signer = key();
    let attacker = key();
    let recipient = key();
    let forged = sign_jws(&json!({"allowed":true}), &attacker, JWS_TYPE, SIGN_KID).unwrap();
    let encrypted =
        encrypt_jwe(&forged, &public_jwk(&recipient).unwrap(), JWE_TYPE, ENC_KID).unwrap();
    let inner = decrypt_jwe(&encrypted, &recipient, JWE_TYPE, ENC_KID).unwrap();
    assert!(verify_jws(
        &inner,
        &public_jwk(&trusted_signer).unwrap(),
        JWS_TYPE,
        SIGN_KID
    )
    .is_err());
}

#[test]
fn rejects_wrong_keys_tampering_and_context_confusion() {
    let signing = key();
    let recipient = key();
    let other = key();
    let public = public_jwk(&signing).unwrap();
    let signed = sign_jws(&json!({"v":3}), &signing, JWS_TYPE, SIGN_KID).unwrap();
    assert!(verify_jws(&signed, &public_jwk(&other).unwrap(), JWS_TYPE, SIGN_KID).is_err());
    assert!(verify_jws(&signed, &public, "another-type", SIGN_KID).is_err());
    assert!(verify_jws(&signed, &public, JWS_TYPE, "other-key").is_err());
    for index in [1, 2] {
        assert!(verify_jws(&alter_segment(&signed, index), &public, JWS_TYPE, SIGN_KID).is_err());
    }
    let encrypted =
        encrypt_jwe(&signed, &public_jwk(&recipient).unwrap(), JWE_TYPE, ENC_KID).unwrap();
    assert!(decrypt_jwe(&encrypted, &other, JWE_TYPE, ENC_KID).is_err());
    assert!(decrypt_jwe(&encrypted, &recipient, "other-type", ENC_KID).is_err());
    assert!(decrypt_jwe(&encrypted, &recipient, JWE_TYPE, "other-key").is_err());
    for index in 1..5 {
        assert!(decrypt_jwe(
            &alter_segment(&encrypted, index),
            &recipient,
            JWE_TYPE,
            ENC_KID
        )
        .is_err());
    }
}

#[test]
fn rejects_header_extensions_duplicates_and_algorithm_confusion() {
    let signing = key();
    let public = public_jwk(&signing).unwrap();
    let signed = sign_jws(&json!({"v":3}), &signing, JWS_TYPE, SIGN_KID).unwrap();
    for forbidden in ["jku", "jwk", "x5u", "zip", "crit", "b64", "unknown"] {
        let mut header = protected_header(&signed, 3).unwrap();
        header[forbidden] = json!("untrusted");
        let modified = replace_header(&signed, &serde_json::to_vec(&header).unwrap());
        assert!(verify_jws(&modified, &public, JWS_TYPE, SIGN_KID).is_err());
    }
    for alg in ["none", "HS256", "ES384"] {
        let mut header = protected_header(&signed, 3).unwrap();
        header["alg"] = json!(alg);
        let modified = replace_header(&signed, &serde_json::to_vec(&header).unwrap());
        assert!(verify_jws(&modified, &public, JWS_TYPE, SIGN_KID).is_err());
    }
    let duplicate = replace_header(
        &signed,
        br#"{"alg":"ES256","alg":"ES256","typ":"koentji-v3-test+jws","kid":"test-sign"}"#,
    );
    assert!(protected_header(&duplicate, 3).is_err());
    let recipient = key();
    let encrypted =
        encrypt_jwe(&signed, &public_jwk(&recipient).unwrap(), JWE_TYPE, ENC_KID).unwrap();
    for (field, value) in [
        ("alg", "dir"),
        ("enc", "A128GCM"),
        ("zip", "DEF"),
        ("cty", "text/plain"),
    ] {
        let mut header = protected_header(&encrypted, 5).unwrap();
        header[field] = json!(value);
        let modified = replace_header(&encrypted, &serde_json::to_vec(&header).unwrap());
        assert!(decrypt_jwe(&modified, &recipient, JWE_TYPE, ENC_KID).is_err());
    }
}

#[test]
fn rejects_duplicate_claims_even_with_a_valid_signature() {
    let signing = key();
    let signer = ES256.signer_from_jwk(&signing).unwrap();
    let mut header = JwsHeader::new();
    header.set_key_id(SIGN_KID);
    header.set_token_type(JWS_TYPE);
    let token = jws::serialize_compact(br#"{"v":3,"v":3}"#, &header, &signer).unwrap();
    assert!(verify_jws(&token, &public_jwk(&signing).unwrap(), JWS_TYPE, SIGN_KID).is_err());
}

#[test]
fn strict_parser_rejects_duplicates_at_every_depth_and_bounds_resources() {
    for bytes in [
        &br#"{"a":1,"a":2}"#[..],
        &br#"{"a":{"x":1,"x":2}}"#[..],
        &br#"[{"a":1,"\u0061":2}]"#[..],
        &b"true false"[..],
        &b""[..],
    ] {
        assert!(parse_strict_json(bytes).is_err());
    }
    let nested = format!("{}0{}", "[".repeat(18), "]".repeat(18));
    assert!(parse_strict_json(nested.as_bytes()).is_err());
    let wide = format!("[{}]", vec!["0"; 1_025].join(","));
    assert!(parse_strict_json(wide.as_bytes()).is_err());
    assert!(parse_strict_json(&vec![b' '; MAX_ENVELOPE_BYTES + 1]).is_err());
    assert_eq!(
        parse_strict_json(br#"{"a":[1,true,null]}"#).unwrap(),
        json!({"a":[1,true,null]})
    );
}

#[test]
fn public_jwk_rejects_private_parameters_wrong_curves_and_invalid_points() {
    let private = key();
    let public = public_jwk(&private).unwrap();
    assert_eq!(public.as_object().unwrap().len(), 4);
    assert!(public.get("d").is_none());
    let serialized_private = serde_json::to_value(&private).unwrap();
    assert!(validate_public_jwk(&serialized_private).is_err());
    for (field, value) in [
        ("kty", "RSA"),
        ("crv", "P-384"),
        ("x", "AA"),
        ("kid", "untrusted"),
    ] {
        let mut changed = public.clone();
        changed[field] = json!(value);
        assert!(validate_public_jwk(&changed).is_err());
    }
    let mut invalid = public.clone();
    invalid["x"] = json!(URL_SAFE_NO_PAD.encode([0; 32]));
    invalid["y"] = json!(URL_SAFE_NO_PAD.encode([0; 32]));
    assert!(validate_public_jwk(&invalid).is_err());
    assert_eq!(thumbprint(&public).unwrap().len(), 43);
}

#[test]
fn rejects_noncompact_padded_truncated_and_oversized_tokens() {
    let signing = key();
    let public = public_jwk(&signing).unwrap();
    for token in ["", "a.b", "a.b.c.d", "{}.{}", " a.b.c", "a=.b.c", "a..c"] {
        assert!(verify_jws(token, &public, JWS_TYPE, SIGN_KID).is_err());
    }
    assert!(protected_header(&"a".repeat(MAX_ENVELOPE_BYTES + 1), 3).is_err());
    assert!(protected_header("a.b.c", 7).is_err());
}

#[test]
fn verifies_go_to_rust_fixture_and_can_emit_rust_to_go_fixture() {
    let fixture =
        parse_strict_json(include_bytes!("fixtures/auth_v3/go-jose-v4.1.9.json")).unwrap();
    assert_eq!(fixture["test_only"], true);
    let signing_private: Jwk = serde_json::from_value(fixture["signing_private"].clone()).unwrap();
    let encryption_private: Jwk =
        serde_json::from_value(fixture["encryption_private"].clone()).unwrap();
    assert_eq!(
        public_jwk(&signing_private).unwrap(),
        fixture["signing_public"]
    );
    assert_eq!(
        public_jwk(&encryption_private).unwrap(),
        fixture["encryption_public"]
    );
    assert_eq!(
        thumbprint(&fixture["signing_public"]).unwrap(),
        fixture["signing_thumbprint"]
    );
    let go_jws = fixture["jws"].as_str().unwrap();
    assert_eq!(
        verify_jws(go_jws, &fixture["signing_public"], JWS_TYPE, SIGN_KID).unwrap(),
        fixture["payload"]
    );
    let go_jwe = fixture["jwe"].as_str().unwrap();
    assert_eq!(
        decrypt_jwe(go_jwe, &encryption_private, JWE_TYPE, ENC_KID).unwrap(),
        go_jws
    );

    // This optional output is explicitly test material for the independent
    // Go verifier; ordinary test runs make no filesystem writes.
    if let Ok(path) = std::env::var("KOENTJI_AUTH_V3_INTEROP_OUTPUT") {
        let signing = key();
        let encryption = key();
        let signing_public = public_jwk(&signing).unwrap();
        let encryption_public = public_jwk(&encryption).unwrap();
        let payload = json!({"v":3,"operation":"interop","producer":"rust-josekit-0.10.4"});
        let signed = sign_jws(&payload, &signing, JWS_TYPE, SIGN_KID).unwrap();
        let encrypted = encrypt_jwe(&signed, &encryption_public, JWE_TYPE, ENC_KID).unwrap();
        let output: Value = json!({
            "test_only":true,
            "signing_private":signing,
            "signing_public":signing_public,
            "encryption_private":encryption,
            "encryption_public":encryption_public,
            "signing_thumbprint":thumbprint(&signing_public).unwrap(),
            "payload":payload,
            "jws":signed,
            "jwe":encrypted,
        });
        std::fs::write(path, serde_json::to_vec_pretty(&output).unwrap()).unwrap();
    }
}

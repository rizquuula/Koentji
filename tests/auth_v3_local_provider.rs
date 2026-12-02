//! Runtime software-provider profile is strict and explicitly experimental.
#![cfg(feature = "ssr")]

use chrono::Utc;
use josekit::jwk::{alg::ec::EcCurve, Jwk};
use koentji::{
    auth_v3::*,
    infrastructure::crypto::{self, local_provider::*},
};
use serde_json::{json, Value};

fn config_bytes(config: &TrialConfig) -> Vec<u8> {
    serde_json::to_vec(config).unwrap()
}

#[tokio::test]
async fn offline_generated_manifest_and_online_keys_support_the_real_provider() {
    let (config, trust) = generate_trial_config(Utc::now().timestamp(), 1).unwrap();
    let claims = crypto::verify_jws(
        &config.manifest,
        &trust["root_public_jwk"],
        MANIFEST_TYPE,
        "trial-root",
    )
    .unwrap();
    assert_eq!(claims["epoch"], 1);
    let (provider, pepper, version) =
        ExperimentalFileProvider::from_bytes(&config_bytes(&config)).unwrap();
    assert_ne!(pepper, [0; 32]);
    assert_eq!(version, "trial-1");
    let client = Jwk::generate_ec_key(EcCurve::P256).unwrap();
    let client_public = crypto::public_jwk(&client).unwrap();
    let signing = Jwk::generate_ec_key(EcCurve::P256).unwrap();
    let proof = crypto::sign_jws(&json!({"v":3}), &signing, AUTH_TYPE, "client").unwrap();
    let request = crypto::encrypt_jwe(
        &proof,
        &claims["encryption_keys"][0]["jwk"],
        REQUEST_ENVELOPE_TYPE,
        "trial-enc",
    )
    .unwrap();
    assert_eq!(provider.decrypt_request(&request).await.unwrap(), proof);
    let now = Utc::now().timestamp();
    let lease = json!({"v":3,"iat":now,"exp":now+300});
    let encrypted = provider
        .seal(LEASE_TYPE, &lease, &client_public, "client")
        .await
        .unwrap();
    let inner = crypto::decrypt_jwe(&encrypted, &client, RESPONSE_ENVELOPE_TYPE, "client").unwrap();
    assert_eq!(
        crypto::verify_jws(
            &inner,
            &claims["signing_keys"][0]["jwk"],
            LEASE_TYPE,
            "trial-sign"
        )
        .unwrap(),
        lease
    );
    let too_long = json!({"iat":now,"exp":now+7200});
    assert!(provider.sign(LEASE_TYPE, &too_long).await.is_err());
}

#[test]
fn invalid_root_expired_manifest_epoch_and_mismatched_online_keys_are_rejected() {
    let now = Utc::now().timestamp();
    let (mut config, _) = generate_trial_config(now, 2).unwrap();
    config.minimum_manifest_epoch = 3;
    assert!(ExperimentalFileProvider::from_bytes(&config_bytes(&config)).is_err());
    config.minimum_manifest_epoch = 2;
    let other = Jwk::generate_ec_key(EcCurve::P256).unwrap();
    config.root_public_jwk = crypto::public_jwk(&other).unwrap();
    assert!(ExperimentalFileProvider::from_bytes(&config_bytes(&config)).is_err());
    let (expired, _) = generate_trial_config(now - 7200, 1).unwrap();
    assert!(ExperimentalFileProvider::from_bytes(&config_bytes(&expired)).is_err());
    let (mut config, _) = generate_trial_config(now, 1).unwrap();
    config.signing_private_jwk = serde_json::from_str(&other.to_string()).unwrap();
    assert!(ExperimentalFileProvider::from_bytes(&config_bytes(&config)).is_err());
    let (mut config, _) = generate_trial_config(now, 1).unwrap();
    config.encryption_private_jwks[0].jwk = config.signing_private_jwk.clone();
    assert!(ExperimentalFileProvider::from_bytes(&config_bytes(&config)).is_err());
    let (mut inconsistent, _) = generate_trial_config(now, 1).unwrap();
    let different: Value = serde_json::from_str(&other.to_string()).unwrap();
    inconsistent.signing_private_jwk["d"] = different["d"].clone();
    assert!(ExperimentalFileProvider::from_bytes(&config_bytes(&inconsistent)).is_err());
    let (config, _) = generate_trial_config(now, 1).unwrap();
    let raw = String::from_utf8(config_bytes(&config)).unwrap();
    let duplicate = raw.replacen("{", "{\"root_kid\":\"forged\",", 1);
    assert!(ExperimentalFileProvider::from_bytes(duplicate.as_bytes()).is_err());
}

#[test]
fn provider_configuration_contains_no_root_private_key() {
    let (config, trust) = generate_trial_config(Utc::now().timestamp(), 1).unwrap();
    assert!(config.root_public_jwk.get("d").is_none());
    assert!(trust["root_public_jwk"].get("d").is_none());
    let config: Value = serde_json::to_value(config).unwrap();
    assert!(config.get("root_private_jwk").is_none());
    assert!(config["signing_private_jwk"]["d"].is_string());
}

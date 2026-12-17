//! Explicitly experimental, exportable software keys for isolated server trials.
//! The root private key is never part of the runtime file or provider.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Arc,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use josekit::jwk::Jwk;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;

use crate::auth_v3::{
    valid_product, ProviderError, V3Error, V3KeyProvider, V3RuntimeBinding, V3Server, ALL_PRODUCTS,
    CHALLENGE_TYPE, MANIFEST_TYPE, REQUEST_ENVELOPE_TYPE, RESPONSE_ENVELOPE_TYPE,
};
use crate::infrastructure::crypto::{self, CryptoError};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrialConfig {
    pub root_kid: String,
    pub root_public_jwk: Value,
    pub manifest: String,
    pub minimum_manifest_epoch: i64,
    pub signing_kid: String,
    pub signing_private_jwk: Value,
    pub current_encryption_kid: String,
    pub encryption_private_jwks: Vec<PrivateKey>,
    pub credential_pepper: String,
    pub pepper_version: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateKey {
    pub kid: String,
    pub jwk: Value,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestKey {
    pub kid: String,
    pub jwk: Value,
    pub not_before: i64,
    pub not_after: i64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub v: u8,
    pub iss: String,
    pub product: String,
    pub epoch: i64,
    pub iat: i64,
    pub exp: i64,
    pub signing_keys: Vec<ManifestKey>,
    pub encryption_keys: Vec<ManifestKey>,
}

/// Verify the offline root and the exact shared manifest profile. Online
/// providers and offline tooling use the same validation rules.
pub fn validate_manifest(
    root_kid: &str,
    root_public_jwk: &Value,
    token: &str,
    minimum_epoch: i64,
) -> Result<Manifest, CryptoError> {
    let manifest: Manifest = serde_json::from_value(crypto::verify_jws(
        token,
        root_public_jwk,
        MANIFEST_TYPE,
        root_kid,
    )?)
    .map_err(|_| CryptoError)?;
    let now = Utc::now().timestamp();
    if manifest.v != 3
        || manifest.iss != "koentji"
        || (manifest.product != ALL_PRODUCTS && !valid_product(&manifest.product))
        || manifest.epoch < 1
        || minimum_epoch < 1
        || manifest.epoch < minimum_epoch
        || manifest.iat > now
        || manifest.exp <= now
        || manifest.exp <= manifest.iat
        || manifest
            .exp
            .checked_sub(manifest.iat)
            .is_none_or(|duration| duration > 86_400)
        || manifest.signing_keys.is_empty()
        || manifest.signing_keys.len() > 8
        || manifest.encryption_keys.is_empty()
        || manifest.encryption_keys.len() > 8
    {
        return Err(CryptoError);
    }
    let mut ids = HashSet::new();
    let mut thumbs = HashSet::new();
    thumbs.insert(crypto::thumbprint(root_public_jwk)?);
    for entry in manifest
        .signing_keys
        .iter()
        .chain(&manifest.encryption_keys)
    {
        if entry.kid.is_empty()
            || entry.kid.len() > 128
            || !entry
                .kid
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-:".contains(&byte))
            || entry.kid == root_kid
            || !ids.insert(entry.kid.clone())
            || !thumbs.insert(crypto::thumbprint(&entry.jwk)?)
            || entry.not_before < manifest.iat
            || entry.not_after > manifest.exp
            || entry.not_after <= entry.not_before
        {
            return Err(CryptoError);
        }
    }
    Ok(manifest)
}

pub struct ExperimentalFileProvider {
    manifest_token: String,
    product_scope: String,
    manifest_epoch: i64,
    root_thumbprint: String,
    manifest_iat: i64,
    manifest_exp: i64,
    signing_kid: String,
    signing: Jwk,
    signing_not_before: i64,
    signing_not_after: i64,
    current_encryption_kid: String,
    decryption: HashMap<String, (Jwk, i64, i64)>,
}
impl ExperimentalFileProvider {
    /// Parse trusted local configuration, verify the offline-root manifest,
    /// and ensure each private key matches its advertised public role.
    pub fn from_bytes(raw: &[u8]) -> Result<(Self, [u8; 32], String), CryptoError> {
        let config: TrialConfig =
            serde_json::from_value(crypto::parse_strict_json(raw)?).map_err(|_| CryptoError)?;
        let manifest = validate_manifest(
            &config.root_kid,
            &config.root_public_jwk,
            &config.manifest,
            config.minimum_manifest_epoch,
        )?;
        let now = Utc::now().timestamp();
        if config.encryption_private_jwks.is_empty() || config.encryption_private_jwks.len() > 8 {
            return Err(CryptoError);
        }
        let signing_entry = manifest
            .signing_keys
            .iter()
            .find(|k| k.kid == config.signing_kid)
            .ok_or(CryptoError)?;
        let signing = private_key(&config.signing_private_jwk)?;
        if crypto::public_jwk(&signing)? != signing_entry.jwk
            || now < signing_entry.not_before
            || now >= signing_entry.not_after
        {
            return Err(CryptoError);
        }
        let mut decryption = HashMap::new();
        for private in config.encryption_private_jwks {
            let entry = manifest
                .encryption_keys
                .iter()
                .find(|k| k.kid == private.kid)
                .ok_or(CryptoError)?;
            let jwk = private_key(&private.jwk)?;
            if crypto::public_jwk(&jwk)? != entry.jwk
                || decryption
                    .insert(private.kid, (jwk, entry.not_before, entry.not_after))
                    .is_some()
            {
                return Err(CryptoError);
            }
        }
        let (_, before, after) = decryption
            .get(&config.current_encryption_kid)
            .ok_or(CryptoError)?;
        if now < *before || now >= *after {
            return Err(CryptoError);
        }
        let pepper_raw = URL_SAFE_NO_PAD
            .decode(&config.credential_pepper)
            .map_err(|_| CryptoError)?;
        let pepper: [u8; 32] = pepper_raw.try_into().map_err(|_| CryptoError)?;
        if pepper.iter().all(|b| *b == 0)
            || URL_SAFE_NO_PAD.encode(pepper) != config.credential_pepper
            || config.pepper_version.is_empty()
            || config.pepper_version.len() > 64
            || !config
                .pepper_version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err(CryptoError);
        }
        Ok((
            Self {
                manifest_token: config.manifest,
                product_scope: manifest.product,
                manifest_epoch: manifest.epoch,
                root_thumbprint: crypto::thumbprint(&config.root_public_jwk)?,
                manifest_iat: manifest.iat,
                manifest_exp: manifest.exp,
                signing_kid: config.signing_kid,
                signing,
                signing_not_before: signing_entry.not_before,
                signing_not_after: signing_entry.not_after,
                current_encryption_kid: config.current_encryption_kid,
                decryption,
            },
            pepper,
            config.pepper_version,
        ))
    }
    fn active(&self) -> Result<i64, ProviderError> {
        let now = Utc::now().timestamp();
        if now < self.manifest_iat || now >= self.manifest_exp {
            return Err(ProviderError);
        }
        Ok(now)
    }
    fn sign_claims(&self, typ: &str, claims: &Value) -> Result<String, ProviderError> {
        let now = self.active()?;
        let iat = claims["iat"].as_i64().ok_or(ProviderError)?;
        let exp = claims["exp"].as_i64().ok_or(ProviderError)?;
        if now < self.signing_not_before
            || now >= self.signing_not_after
            || iat > now
            || exp <= now
            || exp <= iat
            || exp > self.signing_not_after
            || exp > self.manifest_exp
        {
            return Err(ProviderError);
        }
        if typ == CHALLENGE_TYPE {
            let kid = claims["encryption_kid"].as_str().ok_or(ProviderError)?;
            let (_, before, after) = self.decryption.get(kid).ok_or(ProviderError)?;
            if kid != self.current_encryption_kid || now < *before || exp > *after {
                return Err(ProviderError);
            }
        }
        crypto::sign_jws(claims, &self.signing, typ, &self.signing_kid).map_err(|_| ProviderError)
    }
    pub fn manifest_epoch(&self) -> i64 {
        self.manifest_epoch
    }

    /// The public manifest and online key identities were verified by
    /// `from_bytes`; this immutable snapshot is shared by all runtime calls.
    pub fn runtime_binding(
        &self,
        pepper: &[u8; 32],
        pepper_version: &str,
    ) -> Result<V3RuntimeBinding, V3Error> {
        V3RuntimeBinding::new(
            self.manifest_epoch,
            self.manifest_token.clone(),
            self.root_thumbprint.clone(),
            self.manifest_iat..self.manifest_exp,
            pepper,
            pepper_version.to_owned(),
        )
    }
}

pub(crate) fn private_key(value: &Value) -> Result<Jwk, CryptoError> {
    let object = value.as_object().ok_or(CryptoError)?;
    if object.len() != 5
        || ["kty", "crv", "x", "y", "d"]
            .iter()
            .any(|k| !object.contains_key(*k))
    {
        return Err(CryptoError);
    }
    let scalar = object["d"].as_str().ok_or(CryptoError)?;
    let bytes = URL_SAFE_NO_PAD.decode(scalar).map_err(|_| CryptoError)?;
    if bytes.len() != 32 || URL_SAFE_NO_PAD.encode(&bytes) != scalar {
        return Err(CryptoError);
    }
    let key = Jwk::from_bytes(serde_json::to_vec(value).map_err(|_| CryptoError)?)
        .map_err(|_| CryptoError)?;
    // Sign and verify a fixed local self-test to reject inconsistent public
    // coordinates/private scalars before loading the runtime identity.
    let public = crypto::public_jwk(&key)?;
    let proof = crypto::sign_jws(
        &serde_json::json!({"test":"private-key-consistency"}),
        &key,
        "koentji-v3-key-test+jws",
        "key-test",
    )?;
    crypto::verify_jws(&proof, &public, "koentji-v3-key-test+jws", "key-test")?;
    Ok(key)
}

#[async_trait::async_trait]
impl V3KeyProvider for ExperimentalFileProvider {
    fn manifest(&self) -> String {
        self.manifest_token.clone()
    }
    fn product_scope(&self) -> &str {
        &self.product_scope
    }
    fn encryption_kid(&self) -> String {
        self.current_encryption_kid.clone()
    }
    async fn decrypt_request(&self, envelope: &str) -> Result<String, ProviderError> {
        let now = self.active()?;
        let header = crypto::protected_header(envelope, 5).map_err(|_| ProviderError)?;
        let kid = header["kid"].as_str().ok_or(ProviderError)?;
        let (key, before, after) = self.decryption.get(kid).ok_or(ProviderError)?;
        if now < *before || now >= *after {
            return Err(ProviderError);
        }
        crypto::decrypt_jwe(envelope, key, REQUEST_ENVELOPE_TYPE, kid).map_err(|_| ProviderError)
    }
    async fn sign(&self, typ: &str, claims: &Value) -> Result<String, ProviderError> {
        self.sign_claims(typ, claims)
    }
    async fn seal(
        &self,
        typ: &str,
        claims: &Value,
        recipient: &Value,
        recipient_kid: &str,
    ) -> Result<String, ProviderError> {
        let inner = self.sign_claims(typ, claims)?;
        crypto::encrypt_jwe(&inner, recipient, RESPONSE_ENVELOPE_TYPE, recipient_kid)
            .map_err(|_| ProviderError)
    }
}

fn config_error() -> std::io::Error {
    std::io::Error::other("Invalid v3 provider configuration.")
}

/// Disabled by default. Invalid enabled configuration fails startup instead of
/// silently choosing another provider or relaxing the existing cookie posture.
pub async fn from_environment(
    pool: &PgPool,
    cookie_secure: bool,
) -> std::io::Result<Option<Arc<V3Server>>> {
    match std::env::var("AUTH_V3_PROVIDER")
        .unwrap_or_else(|_| "disabled".into())
        .as_str()
    {
        "disabled" => Ok(None),
        "openbao" => {
            match std::env::var("AUTH_V3_ISSUANCE_ENABLED").as_deref() {
                Ok("true") => {}
                Ok("false") | Err(_) => return Ok(None),
                _ => return Err(config_error()),
            }
            let path = std::env::var("AUTH_V3_CONFIG_FILE").map_err(|_| config_error())?;
            let raw = crypto::openbao_provider::read_bounded_file(
                Path::new(&path),
                crypto::MAX_ENVELOPE_BYTES,
            )
            .map_err(|_| config_error())?;
            let (provider, pepper, version) = tokio::time::timeout(
                std::time::Duration::from_secs(15),
                crypto::openbao_provider::OpenBaoProvider::from_bytes(&raw),
            )
            .await
            .map_err(|_| config_error())?
            .map_err(|_| config_error())?;
            let binding = provider
                .runtime_binding(&pepper, &version)
                .map_err(|_| config_error())?;
            let service = V3Server::new(pool.clone(), Arc::new(provider), pepper, version)
                .and_then(|service| service.with_runtime_binding(binding.clone()))
                .map_err(|_| config_error())?;
            binding.promote(pool).await.map_err(|_| config_error())?;
            tracing::info!("OpenBao-backed v3 signing and wrapped-software decryption enabled");
            Ok(Some(Arc::new(service)))
        }
        "experimental-file" => {
            if cookie_secure {
                return Err(std::io::Error::other(
                    "Experimental v3 keys require an isolated development server.",
                ));
            }
            match std::env::var("AUTH_V3_ISSUANCE_ENABLED").as_deref() {
                Ok("true") => {}
                Ok("false") | Err(_) => {
                    tracing::info!("V3 issuance is fenced; v3 endpoints unavailable");
                    return Ok(None);
                }
                _ => return Err(config_error()),
            }
            let path = std::env::var("AUTH_V3_CONFIG_FILE").map_err(|_| config_error())?;
            let metadata = fs::symlink_metadata(Path::new(&path)).map_err(|_| config_error())?;
            if !metadata.is_file() || metadata.len() > crypto::MAX_ENVELOPE_BYTES as u64 {
                return Err(config_error());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o077 != 0 {
                    return Err(config_error());
                }
            }
            let bytes = fs::read(&path).map_err(|_| config_error())?;
            let (provider, pepper, version) =
                ExperimentalFileProvider::from_bytes(&bytes).map_err(|_| config_error())?;
            let binding = provider
                .runtime_binding(&pepper, &version)
                .map_err(|_| config_error())?;
            let service = V3Server::new(pool.clone(), Arc::new(provider), pepper, version)
                .and_then(|service| service.with_runtime_binding(binding.clone()))
                .map_err(|_| config_error())?;
            binding.promote(pool).await.map_err(|_| config_error())?;
            tracing::warn!("Experimental exportable v3 keys enabled for isolated server trial");
            Ok(Some(Arc::new(service)))
        }
        _ => Err(config_error()),
    }
}

/// Generate disposable trial material in a separate offline command. The root
/// private key is used only to sign this manifest and is never returned.
pub fn generate_trial_config(now: i64, epoch: i64) -> Result<(TrialConfig, Value), CryptoError> {
    use josekit::jwk::alg::ec::EcCurve;
    use rand::RngCore;
    if epoch < 1 {
        return Err(CryptoError);
    }
    let root = Jwk::generate_ec_key(EcCurve::P256).map_err(|_| CryptoError)?;
    let signing = Jwk::generate_ec_key(EcCurve::P256).map_err(|_| CryptoError)?;
    let encryption = Jwk::generate_ec_key(EcCurve::P256).map_err(|_| CryptoError)?;
    let root_public = crypto::public_jwk(&root)?;
    let starts_at = now.checked_sub(5).ok_or(CryptoError)?;
    let expires_at = now.checked_add(3600).ok_or(CryptoError)?;
    let manifest = Manifest {
        v: 3,
        iss: "koentji".into(),
        product: ALL_PRODUCTS.into(),
        epoch,
        iat: starts_at,
        exp: expires_at,
        signing_keys: vec![ManifestKey {
            kid: "trial-sign".into(),
            jwk: crypto::public_jwk(&signing)?,
            not_before: starts_at,
            not_after: expires_at,
        }],
        encryption_keys: vec![ManifestKey {
            kid: "trial-enc".into(),
            jwk: crypto::public_jwk(&encryption)?,
            not_before: starts_at,
            not_after: expires_at,
        }],
    };
    let signed = crypto::sign_jws(
        &serde_json::to_value(manifest).map_err(|_| CryptoError)?,
        &root,
        MANIFEST_TYPE,
        "trial-root",
    )?;
    let mut pepper = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut pepper);
    let private_value = |key: Jwk| crypto::parse_strict_json(key.to_string().as_bytes());
    let config = TrialConfig {
        root_kid: "trial-root".into(),
        root_public_jwk: root_public.clone(),
        manifest: signed,
        minimum_manifest_epoch: epoch,
        signing_kid: "trial-sign".into(),
        signing_private_jwk: private_value(signing)?,
        current_encryption_kid: "trial-enc".into(),
        encryption_private_jwks: vec![PrivateKey {
            kid: "trial-enc".into(),
            jwk: private_value(encryption)?,
        }],
        credential_pepper: URL_SAFE_NO_PAD.encode(pepper),
        pepper_version: "trial-1".into(),
    };
    let trust = serde_json::json!({"test_only":true,"root_kid":"trial-root","root_public_jwk":root_public,"minimum_manifest_epoch":epoch});
    Ok((config, trust))
}

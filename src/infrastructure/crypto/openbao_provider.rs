//! OpenBao Transit signing with an explicitly accepted wrapped-software
//! decryption exception. No private signing key, unwrapped decryption JWK,
//! verifier pepper, service-account JWT or OpenBao token belongs in config.

use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use chrono::Utc;
use josekit::jwk::Jwk;
use reqwest::{Client, Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

use super::local_provider::{private_key, validate_manifest, Manifest};
use crate::auth_v3::{
    ProviderError, V3Error, V3KeyProvider, V3RuntimeBinding, CHALLENGE_TYPE, DENIAL_TYPE,
    ENROLLMENT_TYPE, LEASE_TYPE, RECEIPT_TYPE, REQUEST_ENVELOPE_TYPE, RESPONSE_ENVELOPE_TYPE,
};
use crate::infrastructure::crypto::{self, CryptoError, MAX_ENVELOPE_BYTES};

const HTTP_TIMEOUT: Duration = Duration::from_millis(600);
const MAX_TOKEN_BYTES: usize = 4096;
const MAX_JWT_BYTES: usize = 16_384;
const MAX_TOKEN_TTL: u64 = 900;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrappedEncryptionKey {
    pub kid: String,
    pub ciphertext: String,
}

/// Public trust, endpoint/workload identifiers, and Transit ciphertext only.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenBaoConfig {
    pub root_kid: String,
    pub root_public_jwk: Value,
    pub manifest: String,
    pub minimum_manifest_epoch: i64,
    pub signing_kid: String,
    pub signing_key: String,
    pub signing_key_version: u32,
    pub current_encryption_kid: String,
    pub encryption_keys: Vec<WrappedEncryptionKey>,
    pub pepper_ciphertext: String,
    pub pepper_version: String,
    pub bao_url: String,
    pub bao_ca_file: String,
    pub kubernetes_auth_mount: String,
    pub kubernetes_role: String,
    pub service_account_jwt_file: String,
    pub transit_mount: String,
    pub decryption_wrapping_key: String,
    pub pepper_wrapping_key: String,
}

/// Follow a projected volume's intentional symlink, then inspect and read the
/// same descriptor. Atomic ..data replacement cannot mix file generations.
pub fn read_bounded_file(path: &Path, maximum: usize) -> std::io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A substituted FIFO must not block before fstat can reject it.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > maximum as u64 {
        return Err(std::io::Error::other("Invalid provider input file."));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err(std::io::Error::other("Invalid provider input permissions."));
        }
    }
    let mut bytes = Vec::new();
    file.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > maximum {
        return Err(std::io::Error::other("Invalid provider input length."));
    }
    Ok(bytes)
}

#[derive(Clone, Copy)]
enum BaoFailure {
    Denied,
    Unavailable,
}

struct Token {
    value: Zeroizing<String>,
    refresh_at: Instant,
    expires_at: Instant,
    renewable: bool,
}

struct BaoClient {
    http: Client,
    origin: Url,
    auth_mount: String,
    role: String,
    jwt_file: String,
    token: Mutex<Option<Token>>,
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn ciphertext(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("vault:v") else {
        return false;
    };
    let Some((version, body)) = rest.split_once(':') else {
        return false;
    };
    !version.is_empty()
        && version.len() <= 10
        && version.bytes().all(|byte| byte.is_ascii_digit())
        && version.parse::<u32>().is_ok_and(|number| number > 0)
        && !body.is_empty()
        && value.len() <= MAX_ENVELOPE_BYTES / 2
        && STANDARD.decode(body).is_ok()
}

fn short_lived_jwt(raw: &[u8]) -> Result<Zeroizing<String>, BaoFailure> {
    let jwt = Zeroizing::new(
        std::str::from_utf8(raw)
            .map_err(|_| BaoFailure::Unavailable)?
            .trim()
            .to_owned(),
    );
    let parts: Vec<_> = jwt.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
        return Err(BaoFailure::Unavailable);
    }
    let claims = URL_SAFE_NO_PAD
        .decode(parts[1])
        .map_err(|_| BaoFailure::Unavailable)?;
    let claims = crypto::parse_strict_json(&claims).map_err(|_| BaoFailure::Unavailable)?;
    let now = Utc::now().timestamp();
    let issued = claims["iat"].as_i64().ok_or(BaoFailure::Unavailable)?;
    let expires = claims["exp"].as_i64().ok_or(BaoFailure::Unavailable)?;
    // These unverified fields are rejection bounds only. OpenBao's Kubernetes
    // TokenReview authenticates signature, subject and the configured audience.
    if issued > now + 30
        || expires <= now + 10
        || expires <= issued
        || expires.checked_sub(issued).is_none_or(|ttl| ttl > 3660)
        || !(claims["aud"].is_string() || claims["aud"].is_array())
    {
        return Err(BaoFailure::Unavailable);
    }
    Ok(jwt)
}

fn token_from_response(mut response: Value) -> Result<Token, BaoFailure> {
    let auth = response
        .get_mut("auth")
        .and_then(Value::as_object_mut)
        .ok_or(BaoFailure::Unavailable)?;
    let policies = auth
        .get("policies")
        .and_then(Value::as_array)
        .ok_or(BaoFailure::Unavailable)?;
    if policies.is_empty()
        || policies
            .iter()
            .any(|policy| policy.as_str().is_none_or(|policy| policy == "root"))
    {
        return Err(BaoFailure::Unavailable);
    }
    let ttl = auth
        .get("lease_duration")
        .and_then(Value::as_u64)
        .ok_or(BaoFailure::Unavailable)?;
    if ttl == 0 || ttl > MAX_TOKEN_TTL {
        return Err(BaoFailure::Unavailable);
    }
    let renewable = auth
        .get("renewable")
        .and_then(Value::as_bool)
        .ok_or(BaoFailure::Unavailable)?;
    let value = match auth.remove("client_token") {
        Some(Value::String(value)) => Zeroizing::new(value),
        _ => return Err(BaoFailure::Unavailable),
    };
    if value.is_empty()
        || value.len() > MAX_TOKEN_BYTES
        || !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(BaoFailure::Unavailable);
    }
    let now = Instant::now();
    Ok(Token {
        value,
        refresh_at: now + Duration::from_secs(ttl * 4 / 5),
        expires_at: now + Duration::from_secs(ttl),
        renewable,
    })
}

impl BaoClient {
    fn new(config: &OpenBaoConfig) -> Result<Self, CryptoError> {
        let origin = Url::parse(&config.bao_url).map_err(|_| CryptoError)?;
        if origin.scheme() != "https"
            || origin.host_str().is_none()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.path() != "/"
            || config.service_account_jwt_file.is_empty()
        {
            return Err(CryptoError);
        }
        let ca =
            read_bounded_file(Path::new(&config.bao_ca_file), 65_536).map_err(|_| CryptoError)?;
        let certificates = reqwest::Certificate::from_pem_bundle(&ca).map_err(|_| CryptoError)?;
        if certificates.is_empty() {
            return Err(CryptoError);
        }
        let http = Client::builder()
            .tls_backend_native()
            .tls_certs_only(certificates)
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .connection_verbose(false)
            .referer(false)
            .http1_only()
            .timeout(HTTP_TIMEOUT)
            .connect_timeout(Duration::from_millis(300))
            .pool_max_idle_per_host(2)
            .pool_idle_timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| CryptoError)?;
        Ok(Self {
            http,
            origin,
            auth_mount: config.kubernetes_auth_mount.clone(),
            role: config.kubernetes_role.clone(),
            jwt_file: config.service_account_jwt_file.clone(),
            token: Mutex::new(None),
        })
    }

    async fn raw(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        token: Option<&str>,
    ) -> Result<Value, BaoFailure> {
        let url = self
            .origin
            .join(&format!("v1/{path}"))
            .map_err(|_| BaoFailure::Unavailable)?;
        let mut request = self
            .http
            .request(method, url)
            .header("Accept", "application/json")
            .header("Cache-Control", "no-store");
        if let Some(token) = token {
            let mut header = reqwest::header::HeaderValue::from_str(token)
                .map_err(|_| BaoFailure::Unavailable)?;
            header.set_sensitive(true);
            request = request.header("X-Vault-Token", header);
        }
        if let Some(body) = body {
            let body = serde_json::to_vec(body).map_err(|_| BaoFailure::Unavailable)?;
            if body.len() > MAX_ENVELOPE_BYTES {
                return Err(BaoFailure::Unavailable);
            }
            request = request
                .header("Content-Type", "application/json")
                .body(body);
        }
        let mut response = request.send().await.map_err(|_| BaoFailure::Unavailable)?;
        if matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            return Err(BaoFailure::Denied);
        }
        if response.status() != StatusCode::OK
            || response
                .content_length()
                .is_some_and(|length| length > MAX_ENVELOPE_BYTES as u64)
            || response
                .headers()
                .get("content-encoding")
                .is_some_and(|value| value != "identity")
        {
            return Err(BaoFailure::Unavailable);
        }
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| BaoFailure::Unavailable)?
        {
            if bytes.len() + chunk.len() > MAX_ENVELOPE_BYTES {
                return Err(BaoFailure::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        crypto::parse_strict_json(&bytes).map_err(|_| BaoFailure::Unavailable)
    }

    async fn token(&self) -> Result<Zeroizing<String>, BaoFailure> {
        let mut cache = self.token.lock().await;
        if let Some(token) = cache.as_ref() {
            if Instant::now() < token.refresh_at {
                return Ok(Zeroizing::new(token.value.to_string()));
            }
            if token.renewable && Instant::now() < token.expires_at {
                if let Ok(response) = self
                    .raw(
                        Method::POST,
                        "auth/token/renew-self",
                        Some(&json!({"increment":300})),
                        Some(&token.value),
                    )
                    .await
                {
                    if let Ok(renewed) = token_from_response(response) {
                        *cache = Some(renewed);
                        return Ok(Zeroizing::new(
                            cache
                                .as_ref()
                                .ok_or(BaoFailure::Unavailable)?
                                .value
                                .to_string(),
                        ));
                    }
                }
            }
        }
        *cache = None;
        let raw = Zeroizing::new(
            read_bounded_file(Path::new(&self.jwt_file), MAX_JWT_BYTES)
                .map_err(|_| BaoFailure::Unavailable)?,
        );
        let jwt = short_lived_jwt(&raw)?;
        let mut input = json!({"role":self.role,"jwt":jwt.as_str()});
        let response = self
            .raw(
                Method::POST,
                &format!("auth/{}/login", self.auth_mount),
                Some(&input),
                None,
            )
            .await;
        if let Some(Value::String(value)) = input.get_mut("jwt") {
            value.zeroize();
        }
        *cache = Some(token_from_response(response?)?);
        Ok(Zeroizing::new(
            cache
                .as_ref()
                .ok_or(BaoFailure::Unavailable)?
                .value
                .to_string(),
        ))
    }

    async fn api(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, BaoFailure> {
        for attempt in 0..2 {
            let token = self.token().await?;
            match self.raw(method.clone(), path, body, Some(&token)).await {
                Err(BaoFailure::Denied) if attempt == 0 => {
                    let mut cache = self.token.lock().await;
                    if cache
                        .as_ref()
                        .is_some_and(|cached| cached.value.as_str() == token.as_str())
                    {
                        *cache = None;
                    }
                }
                result => return result,
            }
        }
        Err(BaoFailure::Unavailable)
    }

    async fn unwrap(
        &self,
        mount: &str,
        key: &str,
        ciphertext: &str,
    ) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        let mut response = self
            .api(
                Method::POST,
                &format!("{mount}/decrypt/{key}"),
                Some(&json!({"ciphertext":ciphertext})),
            )
            .await
            .map_err(|_| CryptoError)?;
        let plaintext = response
            .get_mut("data")
            .and_then(Value::as_object_mut)
            .and_then(|data| data.remove("plaintext"));
        let Some(Value::String(plaintext)) = plaintext else {
            return Err(CryptoError);
        };
        let plaintext = Zeroizing::new(plaintext);
        let bytes = Zeroizing::new(
            STANDARD
                .decode(plaintext.as_bytes())
                .map_err(|_| CryptoError)?,
        );
        if bytes.is_empty() || bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(CryptoError);
        }
        Ok(bytes)
    }
}

pub struct OpenBaoProvider {
    client: BaoClient,
    config: OpenBaoConfig,
    manifest: Manifest,
    signing_public: Value,
    signing_not_before: i64,
    signing_not_after: i64,
    decryption: HashMap<String, (Jwk, i64, i64)>,
}

impl OpenBaoProvider {
    pub async fn from_bytes(raw: &[u8]) -> Result<(Self, [u8; 32], String), CryptoError> {
        let config: OpenBaoConfig =
            serde_json::from_value(crypto::parse_strict_json(raw)?).map_err(|_| CryptoError)?;
        if [
            &config.signing_key,
            &config.kubernetes_auth_mount,
            &config.kubernetes_role,
            &config.transit_mount,
            &config.decryption_wrapping_key,
            &config.pepper_wrapping_key,
            &config.pepper_version,
        ]
        .iter()
        .any(|value| !component(value))
            || config.pepper_version.len() > 64
            || config.signing_key_version == 0
            || config.encryption_keys.is_empty()
            || config.encryption_keys.len() > 8
            || config.decryption_wrapping_key == config.pepper_wrapping_key
            || !ciphertext(&config.pepper_ciphertext)
            || config
                .encryption_keys
                .iter()
                .any(|key| !ciphertext(&key.ciphertext))
        {
            return Err(CryptoError);
        }
        let manifest = validate_manifest(
            &config.root_kid,
            &config.root_public_jwk,
            &config.manifest,
            config.minimum_manifest_epoch,
        )?;
        let signing = manifest
            .signing_keys
            .iter()
            .find(|entry| entry.kid == config.signing_kid)
            .ok_or(CryptoError)?;
        let signing_public = signing.jwk.clone();
        let (signing_not_before, signing_not_after) = (signing.not_before, signing.not_after);
        let now = Utc::now().timestamp();
        if now < signing_not_before || now >= signing_not_after {
            return Err(CryptoError);
        }
        let client = BaoClient::new(&config)?;
        let key = client
            .api(
                Method::GET,
                &format!("{}/keys/{}", config.transit_mount, config.signing_key),
                None,
            )
            .await
            .map_err(|_| CryptoError)?;
        let key = &key["data"];
        if key["type"] != "ecdsa-p256"
            || key["exportable"] != false
            || key["allow_plaintext_backup"] != false
            || key["derived"] != false
            || key["keys"]
                .get(config.signing_key_version.to_string())
                .is_none()
        {
            return Err(CryptoError);
        }
        for wrapping_key in [&config.decryption_wrapping_key, &config.pepper_wrapping_key] {
            let key = client
                .api(
                    Method::GET,
                    &format!("{}/keys/{wrapping_key}", config.transit_mount),
                    None,
                )
                .await
                .map_err(|_| CryptoError)?;
            let key = &key["data"];
            if key["type"] != "aes256-gcm96"
                || key["exportable"] != false
                || key["allow_plaintext_backup"] != false
                || key["derived"] != false
            {
                return Err(CryptoError);
            }
        }
        let mut decryption = HashMap::new();
        for wrapped in &config.encryption_keys {
            let entry = manifest
                .encryption_keys
                .iter()
                .find(|entry| entry.kid == wrapped.kid)
                .ok_or(CryptoError)?;
            let raw = client
                .unwrap(
                    &config.transit_mount,
                    &config.decryption_wrapping_key,
                    &wrapped.ciphertext,
                )
                .await?;
            let mut value = crypto::parse_strict_json(&raw)?;
            let key = private_key(&value);
            if let Some(Value::String(scalar)) = value.get_mut("d") {
                scalar.zeroize();
            }
            let key = key?;
            if crypto::public_jwk(&key)? != entry.jwk
                || decryption
                    .insert(
                        wrapped.kid.clone(),
                        (key, entry.not_before, entry.not_after),
                    )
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
        let raw_pepper = client
            .unwrap(
                &config.transit_mount,
                &config.pepper_wrapping_key,
                &config.pepper_ciphertext,
            )
            .await?;
        let pepper: [u8; 32] = raw_pepper.as_slice().try_into().map_err(|_| CryptoError)?;
        if pepper.iter().all(|byte| *byte == 0) {
            return Err(CryptoError);
        }
        let version = config.pepper_version.clone();
        let provider = Self {
            client,
            config,
            manifest,
            signing_public,
            signing_not_before,
            signing_not_after,
            decryption,
        };
        // Independently verify a real pinned-version signature before exposing
        // the configured service or promoting its durable runtime binding.
        let test =
            json!({"iat":now,"exp":now+30,"encryption_kid":provider.config.current_encryption_kid});
        provider
            .sign_claims(CHALLENGE_TYPE, &test)
            .await
            .map_err(|_| CryptoError)?;
        Ok((provider, pepper, version))
    }

    pub fn runtime_binding(
        &self,
        pepper: &[u8; 32],
        version: &str,
    ) -> Result<V3RuntimeBinding, V3Error> {
        V3RuntimeBinding::new(
            self.manifest.epoch,
            self.config.manifest.clone(),
            crypto::thumbprint(&self.config.root_public_jwk)?,
            self.manifest.iat..self.manifest.exp,
            pepper,
            version.to_owned(),
        )
    }

    fn active(&self) -> Result<i64, ProviderError> {
        let now = Utc::now().timestamp();
        if now < self.manifest.iat || now >= self.manifest.exp {
            return Err(ProviderError);
        }
        Ok(now)
    }

    async fn sign_claims(&self, typ: &str, claims: &Value) -> Result<String, ProviderError> {
        if ![
            CHALLENGE_TYPE,
            LEASE_TYPE,
            ENROLLMENT_TYPE,
            RECEIPT_TYPE,
            DENIAL_TYPE,
        ]
        .contains(&typ)
        {
            return Err(ProviderError);
        }
        let now = self.active()?;
        let iat = claims["iat"].as_i64().ok_or(ProviderError)?;
        let exp = claims["exp"].as_i64().ok_or(ProviderError)?;
        if now < self.signing_not_before
            || now >= self.signing_not_after
            || iat > now
            || exp <= now
            || exp <= iat
            || exp > self.signing_not_after
            || exp > self.manifest.exp
        {
            return Err(ProviderError);
        }
        if typ == CHALLENGE_TYPE {
            let kid = claims["encryption_kid"].as_str().ok_or(ProviderError)?;
            let (_, before, after) = self.decryption.get(kid).ok_or(ProviderError)?;
            if kid != self.config.current_encryption_kid || now < *before || exp > *after {
                return Err(ProviderError);
            }
        }
        let input = crypto::jws_signing_input(claims, typ, &self.config.signing_kid)
            .map_err(|_| ProviderError)?;
        let response = self.client.api(Method::POST, &format!("{}/sign/{}/sha2-256",self.config.transit_mount,self.config.signing_key),
            Some(&json!({"input":STANDARD.encode(input.as_bytes()),"prehashed":false,"marshaling_algorithm":"jws","key_version":self.config.signing_key_version})))
            .await.map_err(|_| ProviderError)?;
        let signature = response["data"]["signature"]
            .as_str()
            .ok_or(ProviderError)?;
        let prefix = format!("vault:v{}:", self.config.signing_key_version);
        let signature = signature.strip_prefix(&prefix).ok_or(ProviderError)?;
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| ProviderError)?;
        crypto::jws_from_raw_signature(
            &input,
            &signature,
            &self.signing_public,
            typ,
            &self.config.signing_kid,
        )
        .map_err(|_| ProviderError)
    }
}

#[async_trait::async_trait]
impl V3KeyProvider for OpenBaoProvider {
    fn manifest(&self) -> String {
        self.config.manifest.clone()
    }
    fn product_scope(&self) -> &str {
        &self.manifest.product
    }
    fn encryption_kid(&self) -> String {
        self.config.current_encryption_kid.clone()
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
        self.sign_claims(typ, claims).await
    }
    async fn seal(
        &self,
        typ: &str,
        claims: &Value,
        recipient: &Value,
        kid: &str,
    ) -> Result<String, ProviderError> {
        let inner = self.sign_claims(typ, claims).await?;
        crypto::encrypt_jwe(&inner, recipient, RESPONSE_ENVELOPE_TYPE, kid)
            .map_err(|_| ProviderError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(claims: Value) -> Vec<u8> {
        format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap()),
            URL_SAFE_NO_PAD.encode([1u8; 64])
        )
        .into_bytes()
    }

    #[test]
    fn rejects_non_projected_or_expired_workload_credentials() {
        let now = Utc::now().timestamp();
        assert!(short_lived_jwt(&jwt(json!({"iat":now,"exp":now+600,"aud":["openbao"]}))).is_ok());
        for claims in [
            json!({"iat":now,"exp":now+86_400,"aud":["openbao"]}),
            json!({"iat":now-600,"exp":now-1,"aud":["openbao"]}),
            json!({"iat":now+60,"exp":now+600,"aud":["openbao"]}),
            json!({"iat":now,"exp":now+600}),
        ] {
            assert!(short_lived_jwt(&jwt(claims)).is_err());
        }
        assert!(short_lived_jwt(b"static-application-token").is_err());
    }

    #[test]
    fn refuses_root_tokens_and_unbounded_authentication_leases() {
        let valid = || json!({"auth":{"client_token":"synthetic-workload-token","lease_duration":300,"renewable":true,"policies":["koentji-v3"]}});
        assert!(token_from_response(valid()).is_ok());
        let mut root = valid();
        root["auth"]["policies"] = json!(["root"]);
        assert!(token_from_response(root).is_err());
        for ttl in [0, 901, u64::MAX] {
            let mut response = valid();
            response["auth"]["lease_duration"] = json!(ttl);
            assert!(token_from_response(response).is_err());
        }
        let mut injection = valid();
        injection["auth"]["client_token"] = json!("synthetic\r\nheader");
        assert!(token_from_response(injection).is_err());
    }
}

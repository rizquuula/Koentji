//! TLS-backed provider contract tests. Every key and token is synthetic and
//! local to the test; the mock never records or prints credential values.
#![cfg(feature = "ssr")]

use std::{
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use chrono::Utc;
use josekit::{
    jwk::{alg::ec::EcCurve, Jwk},
    jws::{JwsSigner, ES256},
};
use koentji::{
    auth_v3::*,
    infrastructure::crypto::{
        self,
        local_provider::generate_trial_config,
        openbao_provider::{
            read_bounded_file, OpenBaoConfig, OpenBaoProvider, WrappedEncryptionKey,
        },
    },
};
use openssl::{
    asn1::Asn1Time,
    bn::BigNum,
    ec::{EcGroup, EcKey},
    hash::MessageDigest,
    nid::Nid,
    pkey::{PKey, Private},
    ssl::{Ssl, SslAcceptor, SslMethod},
    x509::{
        extension::{BasicConstraints, KeyUsage, SubjectAlternativeName},
        X509NameBuilder, X509,
    },
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};
use tokio_openssl::SslStream;

#[derive(Clone, Copy)]
#[repr(usize)]
enum Fault {
    Healthy = 0,
    LoginDenied,
    LoginRedirect,
    LoginOversized,
    LoginDuplicate,
    WrongSigner,
    WrongDecryptionKey,
    InconsistentDecryptionKey,
    ExportableSigner,
    ExportableWrappingKey,
    SigningUnavailable,
    WrongSignatureVersion,
    RootPolicy,
    RenewInitialToken,
    RenewDeniedAfterJwtRotation,
    ExpiredSigningTokenOnce,
}

struct Mock {
    fault: AtomicUsize,
    requests: AtomicUsize,
    logins: AtomicUsize,
    signatures: AtomicUsize,
    renewals: AtomicUsize,
    invalid_contract: AtomicUsize,
    signing: Jwk,
    other_signing: Jwk,
    decryption: Vec<u8>,
    other_decryption: Vec<u8>,
    inconsistent_decryption: Vec<u8>,
    jwt_file: PathBuf,
}

fn workload_jwt(generation: u8) -> String {
    let now = Utc::now().timestamp();
    let claims = json!({"iat":now,"exp":now+600,"aud":["koentji-openbao"],
        "sub":"system:serviceaccount:koentji:koentji","generation":generation});
    format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(b"{\"alg\":\"RS256\"}"),
        URL_SAFE_NO_PAD.encode(claims.to_string()),
        URL_SAFE_NO_PAD.encode([1u8; 64])
    )
}

struct Reply {
    status: u16,
    extra_headers: &'static str,
    body: String,
}
impl Reply {
    fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            extra_headers: "",
            body: body.to_string(),
        }
    }
}

impl Mock {
    fn reply(&self, method: &str, path: &str, authorized: bool, body: Value) -> Reply {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let fault = self.fault.load(Ordering::SeqCst);
        if path == "/v1/auth/kubernetes/login" {
            let login_number = self.logins.fetch_add(1, Ordering::SeqCst) + 1;
            if method != "POST"
                || authorized
                || body["role"] != "koentji-test"
                || body["jwt"]
                    .as_str()
                    .is_none_or(|jwt| jwt.split('.').count() != 3)
            {
                self.invalid_contract.fetch_add(1, Ordering::SeqCst);
                return Reply::json(400, json!({"errors":["Invalid test request."]}));
            }
            if fault == Fault::RenewDeniedAfterJwtRotation as usize {
                let generation = body["jwt"]
                    .as_str()
                    .and_then(|jwt| jwt.split('.').nth(1))
                    .and_then(|claims| URL_SAFE_NO_PAD.decode(claims).ok())
                    .and_then(|claims| serde_json::from_slice::<Value>(&claims).ok())
                    .and_then(|claims| claims["generation"].as_u64());
                let expected = if login_number == 1 { 1 } else { 2 };
                if generation != Some(expected) {
                    self.invalid_contract.fetch_add(1, Ordering::SeqCst);
                    return Reply::json(
                        403,
                        json!({"errors":["Stale synthetic workload identity."]}),
                    );
                }
            }
            if fault == Fault::LoginDenied as usize {
                return Reply::json(403, json!({"errors":["Synthetic authentication denial."]}));
            }
            if fault == Fault::LoginRedirect as usize {
                return Reply {
                    status: 307,
                    extra_headers: "Location: https://127.0.0.1:1/forbidden\r\n",
                    body: "{}".into(),
                };
            }
            if fault == Fault::LoginOversized as usize {
                return Reply {
                    status: 200,
                    extra_headers: "",
                    body: "x".repeat(32_769),
                };
            }
            if fault == Fault::LoginDuplicate as usize {
                return Reply {
                    status: 200,
                    extra_headers: "",
                    body: "{\"auth\":{},\"auth\":{}}".into(),
                };
            }
            let policies = if fault == Fault::RootPolicy as usize {
                json!(["root"])
            } else {
                json!(["koentji-test"])
            };
            return Reply::json(
                200,
                json!({"auth":{
                    "client_token":"synthetic-test-client-token",
                    "policies":policies,
                    "lease_duration":if fault == Fault::RenewInitialToken as usize
                        || (fault == Fault::RenewDeniedAfterJwtRotation as usize && login_number == 1) { 1 } else { 300 },
                    "renewable":true
                }}),
            );
        }
        if !authorized {
            self.invalid_contract.fetch_add(1, Ordering::SeqCst);
            return Reply::json(403, json!({"errors":["Missing test authorization."]}));
        }
        match (method, path) {
            ("POST", "/v1/auth/token/renew-self") => {
                self.renewals.fetch_add(1, Ordering::SeqCst);
                if fault == Fault::RenewDeniedAfterJwtRotation as usize {
                    // Publish a new projected generation before denying the
                    // old Bao token. Login must re-open the visible symlink.
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::{symlink, PermissionsExt};
                        let directory = self.jwt_file.parent().unwrap();
                        let generation = directory.join("jwt-generation-2");
                        std::fs::create_dir(&generation).unwrap();
                        let next = generation.join("workload.jwt");
                        std::fs::write(&next, workload_jwt(2)).unwrap();
                        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o600))
                            .unwrap();
                        symlink("jwt-generation-2", directory.join("..jwt-next")).unwrap();
                        std::fs::rename(directory.join("..jwt-next"), directory.join("..data"))
                            .unwrap();
                    }
                    #[cfg(not(unix))]
                    {
                        std::fs::write(&self.jwt_file, workload_jwt(2)).unwrap();
                    }
                    return Reply::json(403, json!({"errors":["Synthetic renewal denial."]}));
                }
                Reply::json(
                    200,
                    json!({"auth":{
                        "client_token":"synthetic-test-client-token","policies":["koentji-test"],
                        "lease_duration":300,"renewable":true
                    }}),
                )
            }
            ("GET", "/v1/transit/keys/koentji-signing") => Reply::json(
                200,
                json!({"data":{
                    "type":"ecdsa-p256","exportable":fault == Fault::ExportableSigner as usize,
                    "allow_plaintext_backup":false,"derived":false,"keys":{"1":{}}
                }}),
            ),
            ("GET", "/v1/transit/keys/koentji-decryption")
            | ("GET", "/v1/transit/keys/koentji-pepper") => Reply::json(
                200,
                json!({"data":{
                    "type":"aes256-gcm96",
                    "exportable":fault == Fault::ExportableWrappingKey as usize,
                    "allow_plaintext_backup":false,"derived":false,"keys":{"1":{}}
                }}),
            ),
            ("POST", "/v1/transit/decrypt/koentji-decryption") => {
                if body["ciphertext"] != "vault:v1:ZGVjcnlwdGlvbg==" {
                    self.invalid_contract.fetch_add(1, Ordering::SeqCst);
                    return Reply::json(400, json!({"errors":["Invalid test ciphertext."]}));
                }
                let plaintext = if fault == Fault::WrongDecryptionKey as usize {
                    &self.other_decryption
                } else if fault == Fault::InconsistentDecryptionKey as usize {
                    &self.inconsistent_decryption
                } else {
                    &self.decryption
                };
                Reply::json(
                    200,
                    json!({"data":{"plaintext":STANDARD.encode(plaintext)}}),
                )
            }
            ("POST", "/v1/transit/decrypt/koentji-pepper") => {
                if body["ciphertext"] != "vault:v1:cGVwcGVy" {
                    self.invalid_contract.fetch_add(1, Ordering::SeqCst);
                    return Reply::json(400, json!({"errors":["Invalid test ciphertext."]}));
                }
                Reply::json(
                    200,
                    json!({"data":{"plaintext":STANDARD.encode([91u8;32])}}),
                )
            }
            ("POST", "/v1/transit/sign/koentji-signing/sha2-256") => {
                self.signatures.fetch_add(1, Ordering::SeqCst);
                if fault == Fault::ExpiredSigningTokenOnce as usize {
                    self.fault.store(Fault::Healthy as usize, Ordering::SeqCst);
                    return Reply::json(403, json!({"errors":["Synthetic expired token."]}));
                }
                if fault == Fault::SigningUnavailable as usize {
                    return Reply::json(503, json!({"errors":["Synthetic signing outage."]}));
                }
                if body["prehashed"] != false
                    || body["marshaling_algorithm"] != "jws"
                    || body["key_version"] != 1
                {
                    self.invalid_contract.fetch_add(1, Ordering::SeqCst);
                    return Reply::json(400, json!({"errors":["Invalid signing profile."]}));
                }
                let Some(input) = body["input"]
                    .as_str()
                    .and_then(|value| STANDARD.decode(value).ok())
                else {
                    self.invalid_contract.fetch_add(1, Ordering::SeqCst);
                    return Reply::json(400, json!({"errors":["Invalid signing input."]}));
                };
                let key = if fault == Fault::WrongSigner as usize {
                    &self.other_signing
                } else {
                    &self.signing
                };
                let signature = ES256.signer_from_jwk(key).unwrap().sign(&input).unwrap();
                let version = if fault == Fault::WrongSignatureVersion as usize {
                    2
                } else {
                    1
                };
                Reply::json(
                    200,
                    json!({"data":{"signature":format!("vault:v{version}:{}",URL_SAFE_NO_PAD.encode(signature))}}),
                )
            }
            _ => {
                self.invalid_contract.fetch_add(1, Ordering::SeqCst);
                Reply::json(404, json!({"errors":["Unknown test endpoint."]}))
            }
        }
    }
}

fn tls_identity(local_hostname: bool) -> (PKey<Private>, X509) {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(EcKey::generate(&group).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "Koentji synthetic TLS fixture")
        .unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap())
        .unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    cert.append_extension(BasicConstraints::new().critical().ca().build().unwrap())
        .unwrap();
    cert.append_extension(
        KeyUsage::new()
            .digital_signature()
            .key_cert_sign()
            .build()
            .unwrap(),
    )
    .unwrap();
    let mut san = SubjectAlternativeName::new();
    if local_hostname {
        san.ip("127.0.0.1").dns("localhost");
    } else {
        san.dns("wrong-host.invalid");
    }
    let extension = san.build(&cert.x509v3_context(None, None)).unwrap();
    cert.append_extension(extension).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    (key, cert.build())
}

async fn serve_connection(
    stream: tokio::net::TcpStream,
    acceptor: Arc<SslAcceptor>,
    state: Arc<Mock>,
) {
    let Ok(ssl) = Ssl::new(acceptor.context()) else {
        return;
    };
    let Ok(mut stream) = SslStream::new(ssl, stream) else {
        return;
    };
    if Pin::new(&mut stream).accept().await.is_err() {
        return;
    }
    let mut bytes = Vec::new();
    let header_end = loop {
        if bytes.len() > 16_384 {
            return;
        }
        if let Some(position) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break position + 4;
        }
        let mut chunk = [0; 2048];
        let Ok(count) = stream.read(&mut chunk).await else {
            return;
        };
        if count == 0 {
            return;
        }
        bytes.extend_from_slice(&chunk[..count]);
    };
    let Ok(headers) = std::str::from_utf8(&bytes[..header_end]) else {
        return;
    };
    let first = headers.lines().next().unwrap_or_default().to_owned();
    let mut first = first.split_whitespace();
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let length = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let authorized =
        headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .any(|(name, value)| {
                name.eq_ignore_ascii_case("x-vault-token")
                    && value.trim() == "synthetic-test-client-token"
            });
    if length > 32_768 {
        return;
    }
    while bytes.len() < header_end + length {
        let mut chunk = [0; 2048];
        let Ok(count) = stream.read(&mut chunk).await else {
            return;
        };
        if count == 0 {
            return;
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    let body = if length == 0 {
        json!({})
    } else {
        let Ok(body) = serde_json::from_slice(&bytes[header_end..header_end + length]) else {
            return;
        };
        body
    };
    let reply = state.reply(&method, &path, authorized, body);
    let status = match reply.status {
        200 => "OK",
        307 => "Temporary Redirect",
        400 => "Bad Request",
        403 => "Forbidden",
        503 => "Service Unavailable",
        _ => "Not Found",
    };
    let wire = format!("HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
        reply.status,status,reply.body.len(),reply.extra_headers,reply.body);
    let _ = stream.write_all(wire.as_bytes()).await;
    let _ = stream.shutdown().await;
}

struct Fixture {
    config: OpenBaoConfig,
    manifest: Value,
    state: Arc<Mock>,
    directory: PathBuf,
    server: JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
impl Fixture {
    async fn new(fault: Fault, local_hostname: bool) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "koentji-openbao-provider-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir(&directory).unwrap();
        let (key, cert) = tls_identity(local_hostname);
        let ca = directory.join("ca.pem");
        std::fs::write(&ca, cert.to_pem().unwrap()).unwrap();
        let jwt = directory.join("workload.jwt");
        let now = Utc::now().timestamp();
        std::fs::write(&jwt, workload_jwt(1)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&jwt, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let (trial, _) = generate_trial_config(now, 1).unwrap();
        let manifest = crypto::verify_jws(
            &trial.manifest,
            &trial.root_public_jwk,
            MANIFEST_TYPE,
            &trial.root_kid,
        )
        .unwrap();
        let other = Jwk::generate_ec_key(EcCurve::P256).unwrap();
        let mut inconsistent = trial.encryption_private_jwks[0].jwk.clone();
        inconsistent["d"] = serde_json::from_str::<Value>(&other.to_string()).unwrap()["d"].clone();
        let state = Arc::new(Mock {
            fault: AtomicUsize::new(fault as usize),
            requests: AtomicUsize::new(0),
            logins: AtomicUsize::new(0),
            signatures: AtomicUsize::new(0),
            renewals: AtomicUsize::new(0),
            invalid_contract: AtomicUsize::new(0),
            signing: Jwk::from_bytes(serde_json::to_vec(&trial.signing_private_jwk).unwrap())
                .unwrap(),
            other_signing: Jwk::generate_ec_key(EcCurve::P256).unwrap(),
            decryption: serde_json::to_vec(&trial.encryption_private_jwks[0].jwk).unwrap(),
            other_decryption: other.to_string().into_bytes(),
            inconsistent_decryption: serde_json::to_vec(&inconsistent).unwrap(),
            jwt_file: jwt.clone(),
        });
        let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
        acceptor.set_private_key(&key).unwrap();
        acceptor.set_certificate(&cert).unwrap();
        acceptor.check_private_key().unwrap();
        let acceptor = Arc::new(acceptor.build());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler_state = state.clone();
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let state = handler_state.clone();
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(2),
                        serve_connection(stream, acceptor, state),
                    )
                    .await;
                });
            }
        });
        let config = OpenBaoConfig {
            root_kid: trial.root_kid,
            root_public_jwk: trial.root_public_jwk,
            manifest: trial.manifest,
            minimum_manifest_epoch: 1,
            signing_kid: trial.signing_kid,
            signing_key: "koentji-signing".into(),
            signing_key_version: 1,
            current_encryption_kid: trial.current_encryption_kid,
            encryption_keys: vec![WrappedEncryptionKey {
                kid: "trial-enc".into(),
                ciphertext: "vault:v1:ZGVjcnlwdGlvbg==".into(),
            }],
            pepper_ciphertext: "vault:v1:cGVwcGVy".into(),
            pepper_version: "test-1".into(),
            bao_url: format!("https://127.0.0.1:{port}"),
            bao_ca_file: ca.to_str().unwrap().into(),
            kubernetes_auth_mount: "kubernetes".into(),
            kubernetes_role: "koentji-test".into(),
            service_account_jwt_file: jwt.to_str().unwrap().into(),
            transit_mount: "transit".into(),
            decryption_wrapping_key: "koentji-decryption".into(),
            pepper_wrapping_key: "koentji-pepper".into(),
        };
        Self {
            config,
            manifest,
            state,
            directory,
            server,
        }
    }
    fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&self.config).unwrap()
    }
    async fn load(&self) -> Result<(OpenBaoProvider, [u8; 32], String), crypto::CryptoError> {
        OpenBaoProvider::from_bytes(&self.bytes()).await
    }
}

#[tokio::test]
async fn tls_workload_login_pinned_signing_and_wrapped_decryption_use_the_existing_jose_profile() {
    let fixture = Fixture::new(Fault::Healthy, true).await;
    let (provider, pepper, version) = fixture
        .load()
        .await
        .expect("synthetic TLS provider must load");
    assert_eq!(pepper, [91u8; 32]);
    assert_eq!(version, "test-1");
    let client = Jwk::generate_ec_key(EcCurve::P256).unwrap();
    let client_public = crypto::public_jwk(&client).unwrap();
    let inner = crypto::sign_jws(&json!({"v":3}), &client, AUTH_TYPE, "client").unwrap();
    let request = crypto::encrypt_jwe(
        &inner,
        &fixture.manifest["encryption_keys"][0]["jwk"],
        REQUEST_ENVELOPE_TYPE,
        "trial-enc",
    )
    .unwrap();
    assert_eq!(provider.decrypt_request(&request).await.unwrap(), inner);
    let now = Utc::now().timestamp();
    let claims = json!({"v":3,"iat":now,"exp":now+300});
    let response = provider
        .seal(LEASE_TYPE, &claims, &client_public, "client")
        .await
        .unwrap();
    let inner = crypto::decrypt_jwe(&response, &client, RESPONSE_ENVELOPE_TYPE, "client").unwrap();
    assert_eq!(
        crypto::verify_jws(
            &inner,
            &fixture.manifest["signing_keys"][0]["jwk"],
            LEASE_TYPE,
            "trial-sign"
        )
        .unwrap(),
        claims
    );
    assert_eq!(fixture.state.logins.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.state.signatures.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.state.invalid_contract.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn authentication_redirects_denials_oversized_and_duplicate_responses_fail_closed() {
    for fault in [
        Fault::LoginDenied,
        Fault::LoginRedirect,
        Fault::LoginOversized,
        Fault::LoginDuplicate,
        Fault::RootPolicy,
    ] {
        let fixture = Fixture::new(fault, true).await;
        let result = fixture.load().await;
        assert!(result.is_err());
        assert_eq!(
            result.err().unwrap().to_string(),
            "Invalid cryptographic envelope."
        );
        assert_eq!(fixture.state.logins.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.state.signatures.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn startup_rejects_wrong_signers_decryption_keys_versions_and_exportable_key_metadata() {
    for fault in [
        Fault::WrongSigner,
        Fault::WrongDecryptionKey,
        Fault::InconsistentDecryptionKey,
        Fault::WrongSignatureVersion,
        Fault::ExportableSigner,
        Fault::ExportableWrappingKey,
        Fault::SigningUnavailable,
    ] {
        let fixture = Fixture::new(fault, true).await;
        assert!(fixture.load().await.is_err());
        assert_eq!(fixture.state.invalid_contract.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn explicit_ca_and_hostname_are_required_and_plain_http_is_rejected_before_login() {
    let wrong_hostname = Fixture::new(Fault::Healthy, false).await;
    assert!(wrong_hostname.load().await.is_err());
    assert_eq!(wrong_hostname.state.logins.load(Ordering::SeqCst), 0);
    let mut wrong_ca = Fixture::new(Fault::Healthy, true).await;
    let (_, other_cert) = tls_identity(true);
    let path = wrong_ca.directory.join("wrong-ca.pem");
    std::fs::write(&path, other_cert.to_pem().unwrap()).unwrap();
    wrong_ca.config.bao_ca_file = path.to_str().unwrap().into();
    assert!(wrong_ca.load().await.is_err());
    assert_eq!(wrong_ca.state.logins.load(Ordering::SeqCst), 0);
    let mut plain = Fixture::new(Fault::Healthy, true).await;
    plain.config.bao_url = plain.config.bao_url.replacen("https://", "http://", 1);
    assert!(plain.load().await.is_err());
    assert_eq!(plain.state.requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn runtime_outage_is_sanitized_and_invalid_envelopes_or_lifetimes_do_not_call_bao() {
    let fixture = Fixture::new(Fault::Healthy, true).await;
    let (provider, _, _) = fixture.load().await.unwrap();
    let before = fixture.state.requests.load(Ordering::SeqCst);
    assert!(provider.decrypt_request("malformed").await.is_err());
    let now = Utc::now().timestamp();
    assert!(provider
        .sign(LEASE_TYPE, &json!({"iat":now,"exp":now+7200}))
        .await
        .is_err());
    assert!(provider
        .sign(MANIFEST_TYPE, &json!({"iat":now,"exp":now+60}))
        .await
        .is_err());
    assert_eq!(fixture.state.requests.load(Ordering::SeqCst), before);
    fixture
        .state
        .fault
        .store(Fault::SigningUnavailable as usize, Ordering::SeqCst);
    let error = provider
        .sign(LEASE_TYPE, &json!({"iat":now,"exp":now+60}))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Key provider unavailable.");
    assert_eq!(fixture.state.requests.load(Ordering::SeqCst), before + 1);
}

#[tokio::test]
async fn short_lived_tokens_renew_and_one_denied_signing_call_reauthenticates_once() {
    let fixture = Fixture::new(Fault::RenewInitialToken, true).await;
    let (provider, _, _) = fixture.load().await.unwrap();
    assert_eq!(fixture.state.logins.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.state.renewals.load(Ordering::SeqCst), 1);
    fixture
        .state
        .fault
        .store(Fault::ExpiredSigningTokenOnce as usize, Ordering::SeqCst);
    let now = Utc::now().timestamp();
    let signed = provider
        .sign(LEASE_TYPE, &json!({"iat":now,"exp":now+60}))
        .await
        .unwrap();
    crypto::verify_jws(
        &signed,
        &fixture.manifest["signing_keys"][0]["jwk"],
        LEASE_TYPE,
        "trial-sign",
    )
    .unwrap();
    assert_eq!(fixture.state.logins.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.state.signatures.load(Ordering::SeqCst), 3);
    assert_eq!(fixture.state.invalid_contract.load(Ordering::SeqCst), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn denied_renewal_reopens_the_rotated_projected_jwt_before_relogin() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new(Fault::RenewDeniedAfterJwtRotation, true).await;
    let first = fixture.directory.join("jwt-generation-1");
    std::fs::create_dir(&first).unwrap();
    std::fs::rename(&fixture.state.jwt_file, first.join("workload.jwt")).unwrap();
    symlink("jwt-generation-1", fixture.directory.join("..data")).unwrap();
    symlink("..data/workload.jwt", &fixture.state.jwt_file).unwrap();

    let (provider, _, _) = fixture.load().await.unwrap();
    assert_eq!(fixture.state.renewals.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.state.logins.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.state.invalid_contract.load(Ordering::SeqCst), 0);
    assert_eq!(
        std::fs::read_link(fixture.directory.join("..data")).unwrap(),
        PathBuf::from("jwt-generation-2")
    );
    let now = Utc::now().timestamp();
    let claims = json!({"iat":now,"exp":now+60});
    let signed = provider.sign(LEASE_TYPE, &claims).await.unwrap();
    assert_eq!(
        crypto::verify_jws(
            &signed,
            &fixture.manifest["signing_keys"][0]["jwk"],
            LEASE_TYPE,
            "trial-sign"
        )
        .unwrap(),
        claims
    );
    assert_eq!(fixture.state.renewals.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.state.logins.load(Ordering::SeqCst), 2);
}

#[cfg(unix)]
#[test]
fn projected_symlink_reads_are_bounded_and_follow_atomic_generations() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let directory = std::env::temp_dir().join(format!(
        "koentji-openbao-projection-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir(&directory).unwrap();
    for (name, bytes) in [
        ("generation-1", b"first".as_slice()),
        ("generation-2", b"second".as_slice()),
    ] {
        let generation = directory.join(name);
        std::fs::create_dir(&generation).unwrap();
        std::fs::write(generation.join("config"), bytes).unwrap();
    }
    symlink("generation-1", directory.join("..data")).unwrap();
    symlink("..data/config", directory.join("config")).unwrap();
    assert_eq!(
        read_bounded_file(&directory.join("config"), 16).unwrap(),
        b"first"
    );
    symlink("generation-2", directory.join("..data-next")).unwrap();
    std::fs::rename(directory.join("..data-next"), directory.join("..data")).unwrap();
    assert_eq!(
        read_bounded_file(&directory.join("config"), 16).unwrap(),
        b"second"
    );
    assert!(read_bounded_file(&directory.join("config"), 4).is_err());
    std::fs::set_permissions(
        directory.join("generation-2/config"),
        std::fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    assert!(read_bounded_file(&directory.join("config"), 16).is_err());
    std::fs::remove_dir_all(directory).unwrap();
}

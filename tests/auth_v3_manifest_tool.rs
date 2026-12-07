//! Offline production trust material never enters the runtime configuration.
#![cfg(feature = "ssr")]

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use chrono::Utc;
use koentji::{
    auth_v3::MANIFEST_TYPE,
    infrastructure::crypto::{self, local_provider::generate_trial_config},
};
use serde_json::Value;

struct Workspace(PathBuf);
impl Workspace {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "koentji_offline_root_{}",
            uuid::Uuid::now_v7().simple()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn execute(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_auth-v3-manifest"))
        .args(args)
        .output()
        .unwrap()
}
fn init(directory: &Workspace) -> (PathBuf, Value) {
    let root = directory.path("root.json");
    let trust = directory.path("trust.json");
    let output = execute(&[
        "init-root".as_ref(),
        root.as_os_str(),
        trust.as_os_str(),
        "offline-test-root".as_ref(),
    ]);
    assert!(output.status.success());
    let private: Value = serde_json::from_slice(&std::fs::read(&root).unwrap()).unwrap();
    let public: Value = serde_json::from_slice(&std::fs::read(&trust).unwrap()).unwrap();
    let scalar = private["root_private_jwk"]["d"].as_str().unwrap();
    assert!(!String::from_utf8_lossy(&output.stdout).contains(scalar));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(scalar));
    assert!(public["root_public_jwk"].get("d").is_none());
    assert_eq!(public["test_only"], false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    (root, public)
}
fn claims(directory: &Workspace) -> PathBuf {
    let (config, _) = generate_trial_config(Utc::now().timestamp(), 1).unwrap();
    let value = crypto::verify_jws(
        &config.manifest,
        &config.root_public_jwk,
        MANIFEST_TYPE,
        &config.root_kid,
    )
    .unwrap();
    let path = directory.path("claims.json");
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    path
}
fn sign(root: &Path, claims: &Path, output: &Path) -> Output {
    execute(&[
        "sign".as_ref(),
        root.as_os_str(),
        claims.as_os_str(),
        output.as_os_str(),
    ])
}

#[test]
fn offline_root_signs_a_runtime_verifiable_manifest_without_printing_private_material() {
    let directory = Workspace::new();
    let (root, trust) = init(&directory);
    let claims = claims(&directory);
    let output = directory.path("manifest.jws");
    let signed = sign(&root, &claims, &output);
    assert!(signed.status.success());
    let token = std::fs::read_to_string(&output).unwrap();
    let verified = crypto::verify_jws(
        &token,
        &trust["root_public_jwk"],
        MANIFEST_TYPE,
        "offline-test-root",
    )
    .unwrap();
    let expected: Value = serde_json::from_slice(&std::fs::read(&claims).unwrap()).unwrap();
    assert_eq!(verified, expected);
    let private: Value = serde_json::from_slice(&std::fs::read(&root).unwrap()).unwrap();
    let scalar = private["root_private_jwk"]["d"].as_str().unwrap();
    for bytes in [&signed.stdout, &signed.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains(scalar));
    }
    assert!(!sign(&root, &claims, &output).status.success());
    assert_eq!(std::fs::read_to_string(&output).unwrap(), token);
    let original_root = std::fs::read(&root).unwrap();
    let again = execute(&[
        "init-root".as_ref(),
        root.as_os_str(),
        directory.path("other-trust.json").as_os_str(),
        "replacement-root".as_ref(),
    ]);
    assert!(!again.status.success());
    assert_eq!(std::fs::read(&root).unwrap(), original_root);
}

#[test]
fn offline_signer_rejects_duplicate_or_expired_claims_and_unprotected_root_files() {
    let directory = Workspace::new();
    let (root, _) = init(&directory);
    let claims = claims(&directory);
    let original = std::fs::read_to_string(&claims).unwrap();
    std::fs::write(&claims, original.replacen('{', "{\"v\":3,", 1)).unwrap();
    let output = directory.path("invalid.jws");
    assert!(!sign(&root, &claims, &output).status.success());
    assert!(!output.exists());
    let mut expired: Value = serde_json::from_str(&original).unwrap();
    expired["exp"] = serde_json::json!(Utc::now().timestamp() - 1);
    std::fs::write(&claims, serde_json::to_vec(&expired).unwrap()).unwrap();
    assert!(!sign(&root, &claims, &output).status.success());
    assert!(!output.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&claims, original).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!sign(&root, &claims, &output).status.success());
        assert!(!output.exists());
    }
}

#[cfg(unix)]
#[test]
fn offline_signer_rejects_fifo_inputs_without_waiting_for_a_writer() {
    use std::time::{Duration, Instant};
    let directory = Workspace::new();
    let fifo = directory.path("not-a-root.fifo");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let claims = claims(&directory);
    let output = directory.path("must-not-exist.jws");
    let mut child = Command::new(env!("CARGO_BIN_EXE_auth-v3-manifest"))
        .args([
            "sign".as_ref(),
            fifo.as_os_str(),
            claims.as_os_str(),
            output.as_os_str(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("FIFO input must be rejected without waiting for a writer");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!output.exists());
}

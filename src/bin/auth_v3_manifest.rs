//! Offline root custody and bounded root-signed manifest publication.
//! Private material is read from protected files and is never printed.
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use josekit::jwk::{alg::ec::EcCurve, Jwk};
use koentji::{
    auth_v3::MANIFEST_TYPE,
    infrastructure::crypto::{
        self,
        local_provider::{validate_manifest, Manifest},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct OfflineRoot {
    root_kid: String,
    root_private_jwk: Value,
}

fn invalid(message: &'static str) -> std::io::Error {
    std::io::Error::other(message)
}

fn read_bounded(path: &Path, private: bool) -> std::io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > crypto::MAX_ENVELOPE_BYTES as u64 {
        return Err(invalid("Expected a bounded regular input file."));
    }
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(invalid(
                "Offline root file must be accessible only to its owner.",
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take((crypto::MAX_ENVELOPE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > crypto::MAX_ENVELOPE_BYTES {
        return Err(invalid("Input file exceeds the configured size bound."));
    }
    Ok(bytes)
}

fn write_new(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn safe_kid(kid: &str) -> bool {
    !kid.is_empty()
        && kid.len() <= 128
        && kid
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-:".contains(&byte))
}

fn root_key(root: &OfflineRoot) -> std::io::Result<Jwk> {
    let object = root
        .root_private_jwk
        .as_object()
        .ok_or_else(|| invalid("Invalid offline root."))?;
    if !safe_kid(&root.root_kid)
        || object.len() != 5
        || ["kty", "crv", "x", "y", "d"]
            .iter()
            .any(|key| !object.contains_key(*key))
    {
        return Err(invalid("Invalid offline root."));
    }
    let key = Jwk::from_bytes(
        serde_json::to_vec(&root.root_private_jwk).map_err(|_| invalid("Invalid offline root."))?,
    )
    .map_err(|_| invalid("Invalid offline root."))?;
    let public = crypto::public_jwk(&key).map_err(|_| invalid("Invalid offline root."))?;
    let proof = crypto::sign_jws(
        &json!({"purpose":"offline-root-consistency"}),
        &key,
        "koentji-v3-root-check+jws",
        &root.root_kid,
    )
    .map_err(|_| invalid("Invalid offline root."))?;
    crypto::verify_jws(&proof, &public, "koentji-v3-root-check+jws", &root.root_kid)
        .map_err(|_| invalid("Invalid offline root."))?;
    Ok(key)
}

fn main() -> std::io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|value| value.to_str()) {
        Some("init-root") if args.len() == 4 => {
            let private_path = PathBuf::from(&args[1]);
            let public_path = PathBuf::from(&args[2]);
            let kid = args[3].to_str().filter(|kid| safe_kid(kid))
                .ok_or_else(|| invalid("Invalid public root key ID."))?;
            if private_path == public_path || private_path.try_exists()? || public_path.try_exists()? {
                return Err(invalid("Choose distinct new root and public-trust paths; existing files are never replaced."));
            }
            let key = Jwk::generate_ec_key(EcCurve::P256).map_err(|_| invalid("Root generation failed."))?;
            let public = crypto::public_jwk(&key).map_err(|_| invalid("Root generation failed."))?;
            let root = OfflineRoot {
                root_kid: kid.into(),
                root_private_jwk: crypto::parse_strict_json(key.to_string().as_bytes()).map_err(|_| invalid("Root generation failed."))?,
            };
            let trust = json!({"v":3,"test_only":false,"root_kid":kid,"root_public_jwk":public,"minimum_manifest_epoch":1});
            write_new(&private_path, &serde_json::to_vec_pretty(&root).map_err(|_| invalid("Root encoding failed."))?, true)?;
            write_new(&public_path, &serde_json::to_vec_pretty(&trust).map_err(|_| invalid("Trust encoding failed."))?, false)?;
            println!("Created protected offline root and public trust files. Keep the private file outside server pods and release artifacts.");
        }
        Some("sign") if args.len() == 4 => {
            let root: OfflineRoot = serde_json::from_value(crypto::parse_strict_json(&read_bounded(Path::new(&args[1]), true)?)
                .map_err(|_| invalid("Invalid offline root."))?).map_err(|_| invalid("Invalid offline root."))?;
            let key = root_key(&root)?;
            let public = crypto::public_jwk(&key).map_err(|_| invalid("Invalid offline root."))?;
            let claims = crypto::parse_strict_json(&read_bounded(Path::new(&args[2]), false)?)
                .map_err(|_| invalid("Invalid manifest claims."))?;
            let manifest: Manifest = serde_json::from_value(claims.clone()).map_err(|_| invalid("Invalid manifest claims."))?;
            let token = crypto::sign_jws(&claims, &key, MANIFEST_TYPE, &root.root_kid)
                .map_err(|_| invalid("Manifest signing failed."))?;
            validate_manifest(&root.root_kid, &public, &token, manifest.epoch)
                .map_err(|_| invalid("Manifest roles, validity or key identities failed validation."))?;
            write_new(Path::new(&args[3]), token.as_bytes(), false)?;
            println!("Created verified root-signed manifest. Publish these exact bytes to every server replica; retain the offline root separately.");
        }
        _ => return Err(invalid("Usage: auth-v3-manifest init-root <new-private-file> <new-public-trust> <root-kid> | sign <private-root-file> <public-claims-file> <new-manifest-file>")),
    }
    Ok(())
}

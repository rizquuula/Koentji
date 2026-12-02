//! Generate disposable software keys for a local v3 server trial.
use std::{fs::OpenOptions, io::Write, path::PathBuf};

fn write_new(path: &std::path::Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(if private { 0o600 } else { 0o644 });
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(
        args.next()
            .ok_or("Usage: auth-v3-trial-config <new-config-file> [manifest-epoch]")?,
    );
    let epoch = match args.next() {
        Some(value) => value
            .to_str()
            .ok_or("Invalid manifest epoch.")?
            .parse::<i64>()?,
        None => 1,
    };
    if args.next().is_some() {
        return Err("Unexpected argument.".into());
    }
    let (config, trust) = koentji::infrastructure::crypto::local_provider::generate_trial_config(
        chrono::Utc::now().timestamp(),
        epoch,
    )?;
    let mut trust_path = path.as_os_str().to_os_string();
    trust_path.push(".trust.json");
    let trust_path = PathBuf::from(trust_path);
    write_new(&path, &serde_json::to_vec_pretty(&config)?, true)?;
    write_new(&trust_path, &serde_json::to_vec_pretty(&trust)?, false)?;
    println!("Created experimental config: {}", path.display());
    println!("Created public test trust: {}", trust_path.display());
    println!("Manifest expires in one hour. The offline root private key was not saved.");
    Ok(())
}

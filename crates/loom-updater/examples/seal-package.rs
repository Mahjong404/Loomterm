use ed25519_dalek::{Signer, SigningKey, Verifier};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    if args.len() != 3 {
        return Err("usage: seal-package <package-dir> <raw-seed> <public-key>".into());
    }
    let root = PathBuf::from(&args[0]);
    let seed = fs::read(&args[1])?;
    let seed: [u8; 32] = seed
        .try_into()
        .map_err(|_| "Ed25519 seed must be exactly 32 bytes")?;
    let key = SigningKey::from_bytes(&seed);
    let manifest = fs::read(root.join("loom-install.json"))?;
    let signature = key.sign(&manifest);
    key.verifying_key().verify(&manifest, &signature)?;
    fs::write(root.join("loom-install.sig"), signature.to_bytes())?;
    fs::write(&args[2], key.verifying_key().to_bytes())?;
    Ok(())
}

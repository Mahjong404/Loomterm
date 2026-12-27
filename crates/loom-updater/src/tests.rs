use super::*;
use ed25519_dalek::{Signer, SigningKey};

#[test]
fn signed_inventory_binds_version_alias_and_every_byte() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let package = root.join("package");
    fs::create_dir_all(package.join("bin")).unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    fs::write(
        root.join("loom-release.pub"),
        key.verifying_key().as_bytes(),
    )
    .unwrap();
    let mut m = Manifest {
        version: Version::new(1, 0, 0),
        files: BTreeMap::new(),
    };
    for file in REQUIRED {
        fs::write(package.join(file), file).unwrap();
        m.files
            .insert(file.into(), digest(&package.join(file)).unwrap());
    }
    let sign = |manifest: &Manifest| {
        let data = serde_json::to_vec(manifest).unwrap();
        fs::write(package.join(MANIFEST), &data).unwrap();
        fs::write(package.join("loom-install.sig"), key.sign(&data).to_bytes()).unwrap();
    };
    sign(&m);
    let old = Manifest::installed(&package).unwrap();
    assert!(old.candidate(root, &package).is_err());
    m.version = Version::parse("1.0.0+different").unwrap();
    sign(&m);
    assert!(old.candidate(root, &package).is_err());
    m.version = Version::new(1, 0, 1);
    sign(&m);
    assert_eq!(old.candidate(root, &package).unwrap().0, m);
    fs::write(package.join(ALIAS), b"unmanaged").unwrap();
    assert!(old.candidate(root, &package).is_err());
    fs::remove_file(package.join(ALIAS)).unwrap();
    m.files.insert("../escape".into(), "0".repeat(64));
    sign(&m);
    assert!(Manifest::installed(&package).is_err());
}

#[test]
fn guided_download_checks_precedence_and_local_checksum() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("release");
    fs::write(&file, b"verified").unwrap();
    let info = Download {
        version: Version::new(2, 0, 0),
        url: "https://example.org/download".into(),
        sha256: digest(&file).unwrap(),
    };
    assert!(info.available(&Version::new(1, 0, 0)).unwrap());
    assert!(!info.available(&info.version).unwrap());
    info.verify(&file).unwrap();
    fs::write(&file, b"changed").unwrap();
    assert!(info.verify(&file).is_err());
}

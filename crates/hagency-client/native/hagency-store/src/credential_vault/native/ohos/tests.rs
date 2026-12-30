use super::*;
use crate::credential_vault::{Purpose, Scope, Vault};
use hmac::{Hmac, Mac};
use sha2::Sha256;

#[test]
fn huks_generation_and_session_parameter_sets() {
    use Param::{Bytes, Uint};
    assert_eq!(
        aes_params(ENCRYPT | DECRYPT),
        [
            Uint(0x20000001, 20),
            Uint(0x20000003, 256),
            Uint(0x20000002, 3),
            Uint(0x20000005, 0),
            Uint(0x20000006, 32),
        ]
    );
    let nonce = [3; 12];
    let tag = [7; 16];
    let mut expected = Vec::from(aes_params(ENCRYPT));
    expected.extend([Bytes(0x50000009, &nonce), Bytes(0x50000008, b"aad")]);
    assert_eq!(session_params(&nonce, b"aad", None), expected);
    expected[2] = Uint(0x20000002, 2);
    expected.push(Bytes(0x50002719, &tag));
    assert_eq!(session_params(&nonce, b"aad", Some(&tag)), expected);

    assert_eq!(status(12000006, true), Err(Error::Integrity));
    assert_eq!(status(12000011, true), Err(Error::Integrity));
    assert_eq!(status(12000005, true), Err(Error::Unavailable));
    assert_eq!(status(201, false), Err(Error::Denied));
}

// Host-only stand-in for a session. Authenticate the actual parameters passed
// by Entry so a dropped AAD, swapped reference or edited file fails the test.
fn fixture(params: &[Param<'_>], input: &[u8], decrypt: bool) -> Result<Zeroizing<Vec<u8>>, Error> {
    let [
        Param::Bytes(NONCE, nonce),
        Param::Bytes(ASSOCIATED_DATA, aad),
        rest @ ..,
    ] = &params[5..]
    else {
        panic!("missing GCM parameters");
    };
    assert_eq!(nonce.len(), GCM_IV_LEN);
    let mut mac = Hmac::<Sha256>::new_from_slice(&[4; 32]).unwrap();
    mac.update(nonce);
    mac.update(aad);
    let mut out = Zeroizing::new(input.iter().map(|v| v ^ 0xaa).collect::<Vec<_>>());
    if decrypt {
        let [Param::Bytes(AE_TAG, tag)] = rest else {
            panic!("expected tag")
        };
        mac.update(input);
        mac.verify_truncated_left(tag)
            .map_err(|_| Error::Integrity)?;
    } else {
        assert!(rest.is_empty());
        mac.update(&out);
        out.extend_from_slice(&mac.finalize().into_bytes()[..GCM_TAG_LEN]);
    }
    Ok(out)
}

fn reference(identity: &[u8]) -> SecretRef {
    let scope = Scope::new(&"1".repeat(32), Purpose::Session, identity).unwrap();
    SecretRef::single(scope).unwrap()
}

#[test]
fn envelope_limits_private_atomic_replacement_and_deletion() {
    let root = tempfile::tempdir().unwrap();
    let r = reference(b"me");
    assert!(matches!(
        Entry::new(Path::new("relative"), &r),
        Err(Error::Unavailable)
    ));
    let e = Entry::new(root.path(), &r).unwrap();
    assert_eq!(e.dir, root.path().join("credential-vault-ohos-v1"));
    assert_eq!(e.read(fixture), Err(Error::Missing));
    assert_eq!(e.remove(), Err(Error::Missing));
    let path = e.dir.join(&e.name);
    let mut last_nonce = Vec::new();
    for size in [0, MAX_NATIVE_BYTES, MAX_NATIVE_BYTES, 1] {
        let data = vec![7; size];
        e.write(&data, fixture).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(&raw[..2], &[1, 12]);
        assert_eq!(raw.len(), size + 30);
        assert_ne!(&raw[2..14], last_nonce);
        last_nonce = raw[2..14].to_vec();
        assert_eq!(&*e.read(fixture).unwrap(), &data);
        assert_eq!(std::fs::read_dir(&e.dir).unwrap().count(), 1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&e.dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        e.write(&[0; MAX_NATIVE_BYTES + 1], fixture),
        Err(Error::Invalid)
    );
    assert_eq!(&*e.read(fixture).unwrap(), &[7]);
    e.remove().unwrap();
    assert_eq!(e.read(fixture), Err(Error::Missing));
    assert_eq!(e.remove(), Err(Error::Missing));
}

#[test]
fn authenticated_scope_reference_nonce_ciphertext_and_tag_reject_tampering() {
    let root = tempfile::tempdir().unwrap();
    let r = reference(b"alice");
    let e = Entry::new(root.path(), &r).unwrap();
    assert_eq!(e.aad, r.entry_name().unwrap());
    e.write(b"test credential", fixture).unwrap();
    let raw = std::fs::read(e.dir.join(&e.name)).unwrap();
    for other in [
        reference(b"bob"),
        Vault::fresh_reference(r.scope()).unwrap(),
    ] {
        let dst = Entry::new(root.path(), &other).unwrap();
        write_sealed_file(&dst.dir, &dst.name, &raw).unwrap();
        assert_eq!(dst.read(fixture), Err(Error::Integrity));
        dst.remove().unwrap();
    }
    assert_eq!(&**e.read(fixture).unwrap(), b"test credential");
    for i in [0, 1, 2, 14, raw.len() - 1] {
        let mut changed = raw.clone();
        changed[i] ^= 1;
        write_sealed_file(&e.dir, &e.name, &changed).unwrap();
        assert_eq!(e.read(fixture), Err(Error::Integrity));
    }
}

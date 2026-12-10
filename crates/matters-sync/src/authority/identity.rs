//! Key fingerprints, device identities and device key material
//! (docs/SYNC_KEY_DISTRIBUTION.md "Exact bytes and identities").
//!
//! ```text
//! fingerprint = SHA-384(CBOR([algorithm_label, public_key_bytes]))
//! device_id   = SHA-384(CBOR(["matters-sync/v0/device", signing_fp48, kem_fp48]))
//! root_id     = fingerprint("ML-DSA-87", root_signing_key)
//! ```
//!
//! Identity hashes bind exact key bytes; they do not certify that a key is
//! mathematically valid or that its holder possesses the private half.

use hpke_rs::{Hpke, HpkePrivateKey, Mode};
use hpke_rs_crypto::types::{AeadAlgorithm, KdfAlgorithm, KemAlgorithm};
use minicbor::Encoder;

use super::{Error, Hash, Result};
use crate::record::{generate_signing_key, SigningKey, VerificationKey};

type Provider = hpke_rs_libcrux::HpkeLibcrux<hpke_rs_libcrux::HpkeLibcruxPrng>;

/// Bytes of an MLKEM1024-P384 public key: ML-KEM-1024 (1568) and an
/// uncompressed P-384 point (97).
pub const KEM_PUBLIC_KEY_BYTES: usize = 1665;
/// Bytes of an MLKEM1024-P384 encapsulation: ML-KEM-1024 ciphertext (1568)
/// and an uncompressed P-384 point (97).
pub const KEM_ENCAPSULATION_BYTES: usize = 1665;
/// The fingerprint label of an ML-DSA-87 verification key.
pub const SIGNATURE_KEY_LABEL: &str = "ML-DSA-87";
/// The fingerprint label of an MLKEM1024-P384 public key.
pub const KEM_KEY_LABEL: &str = "MLKEM1024-P384/draft-ietf-hpke-pq-05";
const DEVICE_LABEL: &str = "matters-sync/v0/device";

pub(crate) fn sha384(bytes: &[u8]) -> Hash {
    libcrux_sha2::sha384(bytes)
}

/// The suite's single HPKE configuration: Base mode, MLKEM1024-P384,
/// HKDF-SHA384, AES-256-GCM, with the provider's OS-seeded PRNG.
pub(crate) fn hpke() -> Result<Hpke<Provider>> {
    Hpke::try_new(
        Mode::Base,
        KemAlgorithm::MlKem1024P384,
        KdfAlgorithm::HkdfSha384,
        AeadAlgorithm::Aes256Gcm,
    )
    .map_err(|_| Error::Crypto)
}

/// `SHA-384(CBOR([label, public_key]))`.
pub fn fingerprint(label: &str, public_key: &[u8]) -> Result<Hash> {
    let mut e = Encoder::new(Vec::new());
    e.array(2)?.str(label)?.bytes(public_key)?;
    Ok(sha384(&e.into_writer()))
}

/// The root signer ID: the root signing key's fingerprint.
pub fn root_id(root: &VerificationKey) -> Result<Hash> {
    fingerprint(SIGNATURE_KEY_LABEL, root.as_bytes())
}

/// The device ID binding both of a device's public keys.
pub fn device_id(signing: &VerificationKey, kem: &KemPublicKey) -> Result<Hash> {
    let mut e = Encoder::new(Vec::new());
    e.array(3)?
        .str(DEVICE_LABEL)?
        .bytes(&fingerprint(SIGNATURE_KEY_LABEL, signing.as_bytes())?)?
        .bytes(&fingerprint(KEM_KEY_LABEL, kem.as_bytes())?)?;
    Ok(sha384(&e.into_writer()))
}

/// An MLKEM1024-P384 public key, as the roster lists it. Its size is fixed;
/// its validity is only established by an HPKE operation that uses it.
#[derive(Clone, PartialEq, Eq)]
pub struct KemPublicKey(Box<[u8; KEM_PUBLIC_KEY_BYTES]>);

impl KemPublicKey {
    pub fn from_bytes(bytes: [u8; KEM_PUBLIC_KEY_BYTES]) -> Self {
        Self(Box::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl std::fmt::Debug for KemPublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KemPublicKey(..)")
    }
}

/// An MLKEM1024-P384 private key. Zeroed when dropped (by the provider);
/// never printed or cloned.
pub struct KemPrivateKey(HpkePrivateKey);

impl KemPrivateKey {
    pub(crate) fn hpke(&self) -> &HpkePrivateKey {
        &self.0
    }
}

impl std::fmt::Debug for KemPrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KemPrivateKey(redacted)")
    }
}

/// An MLKEM1024-P384 key pair derived (RFC 9180 `DeriveKeyPair`) from 32
/// bytes of fresh OS entropy. A predictable seed gives a predictable key.
pub fn generate_kem_key(seed: [u8; 32]) -> Result<(KemPrivateKey, KemPublicKey)> {
    let pair = hpke()?.derive_key_pair(&seed).map_err(|_| Error::Crypto)?;
    let (private, public) = pair.into_keys();
    let public = public
        .as_slice()
        .try_into()
        .map_err(|_| Error::Crypto)
        .map(KemPublicKey::from_bytes)?;
    Ok((KemPrivateKey(private), public))
}

/// One device's signing and KEM keys, and the device ID they define.
/// Secret-bearing: no Clone, no serialization, and Debug prints only the ID.
pub struct DeviceKeys {
    id: Hash,
    signing: SigningKey,
    verification: VerificationKey,
    kem_private: KemPrivateKey,
    kem_public: KemPublicKey,
}

impl DeviceKeys {
    /// Generate a device from two independent 32-byte seeds of fresh OS
    /// entropy.
    pub fn generate(signing_seed: [u8; 32], kem_seed: [u8; 32]) -> Result<Self> {
        let (signing, verification) = generate_signing_key(signing_seed);
        let (kem_private, kem_public) = generate_kem_key(kem_seed)?;
        Ok(Self {
            id: device_id(&verification, &kem_public)?,
            signing,
            verification,
            kem_private,
            kem_public,
        })
    }

    pub fn id(&self) -> Hash {
        self.id
    }

    pub fn signing_key(&self) -> &SigningKey {
        &self.signing
    }

    pub fn verification_key(&self) -> &VerificationKey {
        &self.verification
    }

    pub fn kem_public_key(&self) -> &KemPublicKey {
        &self.kem_public
    }

    pub(crate) fn kem_private_key(&self) -> &KemPrivateKey {
        &self.kem_private
    }

    /// This device's roster entry.
    pub fn member(&self, admin: bool) -> Member {
        Member {
            id: self.id,
            signing_key: self.verification.clone(),
            kem_key: self.kem_public.clone(),
            admin,
        }
    }
}

impl std::fmt::Debug for DeviceKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceKeys(redacted)")
    }
}

/// A roster entry `[device48, signing_key2592, kem_key1665, role]`. Role 1
/// is writer+admin, role 0 writer. The ID is checked against both keys when
/// a roster is admitted, not when it is parsed.
#[derive(Clone, Debug)]
pub struct Member {
    pub id: Hash,
    pub signing_key: VerificationKey,
    pub kem_key: KemPublicKey,
    pub admin: bool,
}

impl PartialEq for Member {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.signing_key.as_bytes() == other.signing_key.as_bytes()
            && self.kem_key == other.kem_key
            && self.admin == other.admin
    }
}

impl Eq for Member {}

/// Interoperability of the envelope suite with an independent HPKE
/// implementation, Go's standard `crypto/hpke` (#300): the vectors and the
/// Go oracle are in `tests/vectors/hpke/`. These tests use this crate's own
/// configuration ([`hpke`]) and key derivation ([`generate_kem_key`]).
#[cfg(test)]
mod interop {
    use super::*;
    use hpke_rs::HpkePublicKey;
    use serde_json::{json, Value};

    const GO_SEALED: &str = include_str!("../../tests/vectors/hpke/go-sealed.json");

    fn unhex(v: &Value) -> Vec<u8> {
        let s = v.as_str().unwrap_or_default();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn recipient(vectors: &Value, i: usize) -> (KemPrivateKey, KemPublicKey) {
        let ikm: [u8; 32] = unhex(&vectors["recipients"][i]["ikm_hex"])
            .try_into()
            .unwrap();
        generate_kem_key(ikm).unwrap()
    }

    fn open(k: &KemPrivateKey, enc: &[u8], info: &[u8], aad: &[u8], ct: &[u8]) -> bool {
        hpke()
            .unwrap()
            .open(enc, k.hpke(), info, aad, ct, None, None, None)
            .is_ok()
    }

    fn flipped(bytes: &[u8], at: usize) -> Vec<u8> {
        let mut out = bytes.to_vec();
        out[at] ^= 1;
        out
    }

    /// Open every case of `vectors` with this crate's suite, and refuse
    /// each one tampered with the same six ways the Go oracle tries.
    fn opens_and_refuses(vectors: &Value) {
        assert_eq!(
            (&vectors["kem_id"], &vectors["kdf_id"], &vectors["aead_id"]),
            (&json!(0x0051), &json!(0x0002), &json!(0x0002)),
            "MLKEM1024-P384, HKDF-SHA384, AES-256-GCM"
        );
        let other = generate_kem_key([99; 32]).unwrap().0;
        for c in vectors["cases"].as_array().unwrap() {
            let (k, _) = recipient(vectors, c["recipient"].as_u64().unwrap() as usize);
            let (enc, info, aad, ct) = (
                unhex(&c["enc_hex"]),
                unhex(&c["info_hex"]),
                unhex(&c["aad_hex"]),
                unhex(&c["ciphertext_hex"]),
            );
            let name = c["name"].as_str().unwrap();
            let opened = hpke()
                .unwrap()
                .open(&enc, k.hpke(), &info, &aad, &ct, None, None, None)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(opened, unhex(&c["plaintext_hex"]), "{name}");
            let more = |b: &[u8]| [b, b"x"].concat();
            for (how, refused) in [
                (
                    "flipped enc",
                    !open(&k, &flipped(&enc, enc.len() - 1), &info, &aad, &ct),
                ),
                (
                    "flipped ciphertext",
                    !open(&k, &enc, &info, &aad, &flipped(&ct, 0)),
                ),
                (
                    "flipped tag",
                    !open(&k, &enc, &info, &aad, &flipped(&ct, ct.len() - 1)),
                ),
                ("other info", !open(&k, &enc, &more(&info), &aad, &ct)),
                ("other aad", !open(&k, &enc, &info, &more(&aad), &ct)),
                ("other recipient", !open(&other, &enc, &info, &aad, &ct)),
            ] {
                assert!(refused, "{name}: {how} opened");
            }
        }
    }

    #[test]
    fn go_derives_the_same_keys_and_its_ciphertexts_open_here() {
        let go: Value = serde_json::from_str(GO_SEALED).unwrap();
        assert!(go["oracle"].as_str().unwrap().contains("crypto/hpke"));
        for (i, r) in go["recipients"].as_array().unwrap().iter().enumerate() {
            let (_, public) = recipient(&go, i);
            assert_eq!(
                hex(public.as_bytes()),
                r["public_key_hex"].as_str().unwrap(),
                "recipient {i}"
            );
            assert_eq!(public.as_bytes().len(), KEM_PUBLIC_KEY_BYTES);
        }
        for c in go["cases"].as_array().unwrap() {
            assert_eq!(unhex(&c["enc_hex"]).len(), KEM_ENCAPSULATION_BYTES);
        }
        opens_and_refuses(&go);
    }

    #[test]
    fn what_this_crate_seals_for_go_opens_here_too() {
        let rust: Value =
            serde_json::from_str(include_str!("../../tests/vectors/hpke/rust-sealed.json"))
                .unwrap();
        let go: Value = serde_json::from_str(GO_SEALED).unwrap();
        assert_eq!(
            rust["recipients"], go["recipients"],
            "sealed to Go's recipients"
        );
        opens_and_refuses(&rust);
    }

    /// Seal Go's cases to Go's recipients with this crate's suite, for
    /// the Go oracle's `check` to open: `cargo test -p matters-sync --lib
    /// write_rust_sealed_vectors -- --ignored`, then commit the file.
    #[test]
    #[ignore = "regenerates tests/vectors/hpke/rust-sealed.json"]
    fn write_rust_sealed_vectors() {
        let go: Value = serde_json::from_str(GO_SEALED).unwrap();
        let mut cases = Vec::new();
        for c in go["cases"].as_array().unwrap() {
            let (_, public) = recipient(&go, c["recipient"].as_u64().unwrap() as usize);
            let (enc, ct) = hpke()
                .unwrap()
                .seal(
                    &HpkePublicKey::from(public.as_bytes()),
                    &unhex(&c["info_hex"]),
                    &unhex(&c["aad_hex"]),
                    &unhex(&c["plaintext_hex"]),
                    None,
                    None,
                    None,
                )
                .unwrap();
            let mut sealed = c.clone();
            sealed["enc_hex"] = json!(hex(&enc));
            sealed["ciphertext_hex"] = json!(hex(&ct));
            cases.push(sealed);
        }
        let out = json!({
            "oracle": "matters-sync (hpke-rs 0.8.0, libcrux provider)",
            "kem_id": 0x0051, "kdf_id": 0x0002, "aead_id": 0x0002,
            "recipients": go["recipients"],
            "cases": cases,
        });
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/vectors/hpke/rust-sealed.json"
        );
        std::fs::write(path, serde_json::to_string_pretty(&out).unwrap() + "\n").unwrap();
    }
}

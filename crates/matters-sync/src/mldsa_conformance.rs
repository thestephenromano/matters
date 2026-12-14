//! ML-DSA-87 against independent references (#300). Matters signs every
//! record, control and session with pure ML-DSA-87 and a context string
//! (FIPS 204's external interface), through libcrux-ml-dsa.
//!
//! - **NIST ACVP** (`tests/vectors/mldsa/acvp-mldsa87.json`, extracted by
//!   `acvp_extract.py` from usnistgov/ACVP-Server at a pinned commit): key
//!   generation from seeds, deterministic and randomised signing with a
//!   context, and verification, including the cases that must fail.
//! - **Go's `crypto/mldsa`** (`tests/vectors/mldsa/oracle.go`): the same
//!   verification keys from the same seeds; byte-identical deterministic
//!   signatures under each of Matters' contexts; and each side verifying the
//!   other's signatures. CI runs the Go side.
//!
//! Key generation runs through this crate's [`generate_signing_key`];
//! signing and verification through the same libcrux functions production
//! calls, with the inputs each reference gives.

use libcrux_ml_dsa::ml_dsa_87::{self, MLDSA87Signature, MLDSA87SigningKey};
use serde_json::{json, Value};

use crate::record::{generate_signing_key, VERIFICATION_KEY_BYTES};
use crate::wire::SIGNATURE_BYTES;

const ACVP: &str = include_str!("../tests/vectors/mldsa/acvp-mldsa87.json");
const GO_SIGNED: &str = include_str!("../tests/vectors/mldsa/go-signed.json");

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

fn array<const N: usize>(v: &Value) -> [u8; N] {
    unhex(v).try_into().unwrap()
}

fn tests<'a>(acvp: &'a Value, mode: &str) -> Vec<(&'a Value, &'a Value)> {
    acvp["groups"][mode]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["tests"].as_array().unwrap().iter().map(move |t| (g, t)))
        .collect()
}

#[test]
fn acvp_key_generation_from_seeds() {
    let acvp: Value = serde_json::from_str(ACVP).unwrap();
    let cases = tests(&acvp, "keyGen");
    assert_eq!(cases.len(), 25);
    for (_, t) in cases {
        let id = &t["tcId"];
        let (_, verification) = generate_signing_key(array(&t["seed"]));
        assert_eq!(
            hex(verification.as_bytes()),
            t["pk"].as_str().unwrap().to_lowercase(),
            "keyGen {id}"
        );
        let pair = ml_dsa_87::generate_key_pair(array(&t["seed"]));
        assert_eq!(
            hex(pair.signing_key.as_slice()),
            t["sk"].as_str().unwrap().to_lowercase(),
            "keyGen {id}"
        );
    }
}

#[test]
fn acvp_signing_with_a_context_deterministic_and_randomised() {
    let acvp: Value = serde_json::from_str(ACVP).unwrap();
    let cases = tests(&acvp, "sigGen");
    assert_eq!(cases.len(), 30);
    for (g, t) in cases {
        let id = &t["tcId"];
        let key = MLDSA87SigningKey::new(array(&t["sk"]));
        // FIPS 204: a deterministic signature uses 32 zero bytes.
        let rnd = match g["deterministic"].as_bool().unwrap() {
            true => [0; 32],
            false => array(&t["rnd"]),
        };
        let signature = ml_dsa_87::sign(&key, &unhex(&t["message"]), &unhex(&t["context"]), rnd)
            .unwrap_or_else(|e| panic!("sigGen {id}: {e:?}"));
        assert_eq!(
            hex(signature.as_ref()),
            t["signature"].as_str().unwrap().to_lowercase(),
            "sigGen {id}"
        );
    }
}

#[test]
fn acvp_verification_accepts_and_refuses_as_expected() {
    let acvp: Value = serde_json::from_str(ACVP).unwrap();
    let cases = tests(&acvp, "sigVer");
    assert_eq!(cases.len(), 15);
    let (mut accepted, mut refused) = (0, 0);
    for (_, t) in cases {
        let id = &t["tcId"];
        let verification =
            crate::record::VerificationKey::from_bytes(array::<VERIFICATION_KEY_BYTES>(&t["pk"]));
        let signature = unhex(&t["signature"]);
        let verified = match <[u8; SIGNATURE_BYTES]>::try_from(signature.as_slice()) {
            Ok(bytes) => ml_dsa_87::verify(
                &verification.0,
                &unhex(&t["message"]),
                &unhex(&t["context"]),
                &MLDSA87Signature::new(bytes),
            )
            .is_ok(),
            // A signature of another length is refused before verification.
            Err(_) => false,
        };
        let expected = t["testPassed"].as_bool().unwrap();
        assert_eq!(verified, expected, "sigVer {id}: {}", t["reason"]);
        if expected {
            accepted += 1;
        } else {
            refused += 1;
        }
    }
    assert!(accepted > 0 && refused > 0, "both outcomes are exercised");
}

fn signer(go: &Value, i: usize) -> (crate::record::SigningKey, crate::record::VerificationKey) {
    generate_signing_key(array(&go["signers"][i]["seed_hex"]))
}

#[test]
fn go_derives_the_same_keys_and_signs_byte_for_byte_the_same() {
    let go: Value = serde_json::from_str(GO_SIGNED).unwrap();
    assert!(go["oracle"].as_str().unwrap().contains("crypto/mldsa"));
    for (i, s) in go["signers"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            hex(signer(&go, i).1.as_bytes()),
            s["public_key_hex"].as_str().unwrap(),
            "signer {i}"
        );
    }
    let contexts: Vec<&str> = go["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["context"].as_str().unwrap())
        .collect();
    for context in [
        "matters-sync/v0/data",
        "matters-sync/v0/snapshot",
        "matters-sync/v0/genesis",
        "matters-sync/v0/membership",
        "matters-sync/v0/root_recovery",
        "matters-sync/v0/writer_start",
        "matters-sync/v0/writer_handoff",
        "matters-sync/v0/key_envelope",
        "matters-sync/v0/enrollment_request",
        crate::authority::SESSION_LABEL,
    ] {
        assert!(contexts.contains(&context), "{context} is covered");
    }
    for c in go["cases"].as_array().unwrap() {
        let (key, verification) = signer(&go, c["signer"].as_u64().unwrap() as usize);
        let (message, context) = (
            unhex(&c["message_hex"]),
            c["context"].as_str().unwrap().as_bytes(),
        );
        // Go's SignDeterministic: FIPS 204 with 32 zero bytes of randomness.
        let ours = ml_dsa_87::sign(&key.0, &message, context, [0; 32]).unwrap();
        assert_eq!(
            hex(ours.as_ref()),
            c["signature_hex"].as_str().unwrap(),
            "{}",
            String::from_utf8_lossy(context)
        );
        let theirs = MLDSA87Signature::new(array(&c["signature_hex"]));
        assert!(ml_dsa_87::verify(&verification.0, &message, context, &theirs).is_ok());
    }
}

/// Sign Go's cases with non-zero randomness (case `i` uses 32 bytes of
/// `i + 1`, so the file is reproducible and every signature differs from
/// Go's deterministic one), for the Go oracle's `check` to
/// verify: `cargo test -p matters-sync --lib write_rust_signed_vectors --
/// --ignored`, then commit the file.
#[test]
#[ignore = "regenerates tests/vectors/mldsa/rust-signed.json"]
fn write_rust_signed_vectors() {
    let go: Value = serde_json::from_str(GO_SIGNED).unwrap();
    let mut cases = Vec::new();
    for (i, c) in go["cases"].as_array().unwrap().iter().enumerate() {
        let (key, _) = signer(&go, c["signer"].as_u64().unwrap() as usize);
        let rnd = [i as u8 + 1; 32];
        let signature = ml_dsa_87::sign(
            &key.0,
            &unhex(&c["message_hex"]),
            c["context"].as_str().unwrap().as_bytes(),
            rnd,
        )
        .unwrap();
        let mut signed = c.clone();
        signed["signature_hex"] = json!(hex(signature.as_ref()));
        cases.push(signed);
    }
    let out = json!({
        "oracle": "matters-sync (libcrux-ml-dsa 0.0.11), signing with non-zero randomness",
        "signers": go["signers"],
        "cases": cases,
    });
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/vectors/mldsa/rust-signed.json"
    );
    std::fs::write(path, serde_json::to_string_pretty(&out).unwrap() + "\n").unwrap();
}

#[test]
fn what_this_crate_signs_for_go_verifies_here_too() {
    let rust: Value =
        serde_json::from_str(include_str!("../tests/vectors/mldsa/rust-signed.json")).unwrap();
    let go: Value = serde_json::from_str(GO_SIGNED).unwrap();
    assert_eq!(rust["signers"], go["signers"]);
    for (ours, theirs) in rust["cases"]
        .as_array()
        .unwrap()
        .iter()
        .zip(go["cases"].as_array().unwrap())
    {
        assert_ne!(
            ours["signature_hex"], theirs["signature_hex"],
            "randomised, unlike Go's"
        );
        let (_, verification) = signer(&rust, ours["signer"].as_u64().unwrap() as usize);
        let signature = MLDSA87Signature::new(array(&ours["signature_hex"]));
        assert!(ml_dsa_87::verify(
            &verification.0,
            &unhex(&ours["message_hex"]),
            ours["context"].as_str().unwrap().as_bytes(),
            &signature
        )
        .is_ok());
    }
}

//! libcrux's backends against one another (#300). ML-KEM-1024 (inside the
//! MLKEM1024-P384 envelopes) and ML-DSA-87 (every signature) each have a
//! portable backend, an AVX2 one on x86_64 and a NEON one on aarch64; the
//! production entry points pick one at run time. For fixed inputs, every
//! backend this build and CPU offer must give byte-identical keys,
//! encapsulations, shared secrets and signatures, and the same as the
//! production entry points. A backend that is not available is reported,
//! not silently passed: with `MATTERS_REQUIRE_BACKEND` set (`avx2` or
//! `neon`), as CI sets it, a build that did not compare that backend fails.
//! CI runs this, and every other vector test, on x86_64 and aarch64, each
//! built with and without its SIMD backend.

use libcrux_ml_dsa::ml_dsa_87;
use libcrux_ml_kem::mlkem1024;

/// ML-DSA-87 through backend `$m`: keys from two seeds, and signatures
/// under contexts, messages and randomness, each verified.
macro_rules! dsa {
    ($($m:ident)::+) => {{
        let mut transcript = Vec::new();
        for seed in [[0u8; 32], [0x5a; 32]] {
            let pair = $($m)::+::generate_key_pair(seed);
            transcript.extend_from_slice(pair.verification_key.as_slice());
            transcript.extend_from_slice(pair.signing_key.as_slice());
            for (message, context, rnd) in [
                (&b""[..], &b""[..], [0u8; 32]),
                (&b"a record"[..], &b"matters-sync/v0/data"[..], [0u8; 32]),
                (&[7u8; 4096][..], &b"matters-sync/v0/membership"[..], [0x33; 32]),
            ] {
                let signature = $($m)::+::sign(&pair.signing_key, message, context, rnd).unwrap();
                assert!($($m)::+::verify(&pair.verification_key, message, context, &signature).is_ok());
                transcript.extend_from_slice(signature.as_ref());
            }
        }
        transcript
    }};
}

/// ML-KEM-1024 through backend `$m`: keys from two seeds, encapsulation
/// under fixed randomness, and decapsulation to the same secret.
macro_rules! kem {
    ($($m:ident)::+) => {{
        let mut transcript = Vec::new();
        for seed in [[0u8; 64], [0xa5; 64]] {
            let pair = $($m)::+::generate_key_pair(seed);
            transcript.extend_from_slice(pair.pk());
            transcript.extend_from_slice(pair.sk());
            for rnd in [[0u8; 32], [0x11; 32]] {
                let (ciphertext, secret) = $($m)::+::encapsulate(pair.public_key(), rnd);
                let opened = $($m)::+::decapsulate(pair.private_key(), &ciphertext);
                assert_eq!(opened, secret);
                transcript.extend_from_slice(ciphertext.as_slice());
                transcript.extend_from_slice(&secret);
            }
        }
        transcript
    }};
}

/// Each optimised backend this build and CPU offer, by name, with what it
/// gives for the inputs `$run` takes.
macro_rules! optimized {
    ($run:ident, $avx2:ident, $neon:ident, $($m:ident)::+) => {{
        #[allow(unused_mut)]
        let mut offered: Vec<(&str, Vec<u8>)> = Vec::new();
        #[cfg(all(libcrux_simd256, target_arch = "x86_64"))]
        if std::is_x86_feature_detected!("avx2") {
            offered.push(("avx2", $run!($($m)::+::$avx2)));
        }
        #[cfg(all(libcrux_simd128, target_arch = "aarch64"))]
        offered.push(("neon", $run!($($m)::+::$neon)));
        offered
    }};
}

/// Fail if CI asked for a backend this build and CPU did not compare.
fn required(compared: &[&str]) {
    if let Ok(backend) = std::env::var("MATTERS_REQUIRE_BACKEND") {
        assert!(
            compared.contains(&backend.as_str()),
            "{backend} was required but only {compared:?} were compared"
        );
    }
}

#[test]
fn every_backend_signs_byte_for_byte_like_the_portable_one() {
    let portable = dsa!(ml_dsa_87::portable);
    assert_eq!(dsa!(ml_dsa_87), portable, "the production entry points");
    let offered = optimized!(dsa, avx2, neon, ml_dsa_87);
    for (name, transcript) in &offered {
        assert_eq!(transcript, &portable, "ML-DSA-87 {name}");
    }
    let names: Vec<&str> = offered.iter().map(|(name, _)| *name).collect();
    eprintln!("ML-DSA-87 backends compared with portable: {names:?}");
    required(&names);
}

#[test]
fn every_backend_encapsulates_byte_for_byte_like_the_portable_one() {
    let portable = kem!(mlkem1024::portable);
    assert_eq!(kem!(mlkem1024), portable, "the production entry points");
    let offered = optimized!(kem, avx2, neon, mlkem1024);
    for (name, transcript) in &offered {
        assert_eq!(transcript, &portable, "ML-KEM-1024 {name}");
    }
    let names: Vec<&str> = offered.iter().map(|(name, _)| *name).collect();
    eprintln!("ML-KEM-1024 backends compared with portable: {names:?}");
    required(&names);
}

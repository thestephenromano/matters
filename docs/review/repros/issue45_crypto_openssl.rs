//! Review-only independent ML-DSA-87 oracle. Copy to matters-sync/tests/ to run.
//! Uses only public fixture seeds; OpenSSL's generated private key is removed on drop.
use matters_sync::wire::{self, Context, Header, Kind};
use matters_sync::{
    authority, control_signature, generate_signing_key, seal, verify, ContentKey, VerificationKey,
};
use std::{fs, path::PathBuf, process::Command};

struct Oracle(PathBuf);
impl Drop for Oracle {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove oracle scratch and key");
    }
}
impl Oracle {
    fn run(&self, args: &[&str]) -> bool {
        let o = Command::new("openssl")
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        if !o.status.success() {
            eprintln!(
                "expected rejection or error: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        }
        o.status.success()
    }
    fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.0.join(name), bytes).unwrap();
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }
    fn verify(&self, context: &str) -> bool {
        self.run(&[
            "pkeyutl",
            "-verify",
            "-rawin",
            "-pubin",
            "-inkey",
            "rust.der",
            "-keyform",
            "DER",
            "-in",
            "message",
            "-sigfile",
            "signature",
            "-pkeyopt",
            &format!("context-string:{context}"),
        ])
    }
    fn sign(&self, context: &str) -> [u8; wire::SIGNATURE_BYTES] {
        assert!(self.run(&[
            "pkeyutl",
            "-sign",
            "-rawin",
            "-inkey",
            "openssl.pem",
            "-in",
            "message",
            "-out",
            "signature",
            "-pkeyopt",
            &format!("context-string:{context}")
        ]));
        self.read("signature").try_into().unwrap()
    }
    fn check_rust(&self, message: &[u8], signature: &[u8], context: &str) {
        self.write("message", message);
        self.write("signature", signature);
        assert!(self.verify(context));
        assert!(!self.verify("wrong-domain"));
        let mut bad = message.to_vec();
        bad[0] ^= 1;
        self.write("message", &bad);
        assert!(!self.verify(context));
        self.write("message", message);
        let mut bad = signature.to_vec();
        bad[0] ^= 1;
        self.write("signature", &bad);
        assert!(!self.verify(context));
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn production_transcripts_interoperate_with_openssl_mldsa87() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/crypto-review-45");
    fs::create_dir_all(&root).unwrap();
    let path = root.join(format!("openssl-scratch-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let o = Oracle(path);
    assert!(o.run(&["genpkey", "-algorithm", "ML-DSA-87", "-out", "openssl.pem"]));
    assert!(o.run(&[
        "pkey",
        "-in",
        "openssl.pem",
        "-pubout",
        "-outform",
        "DER",
        "-out",
        "openssl.der"
    ]));
    // SubjectPublicKeyInfo: ML-DSA-87 OID, no parameters, BIT STRING.
    let prefix = unhex("30820a32300b060960864801650304031303820a2100");
    let der = o.read("openssl.der");
    assert_eq!(&der[..prefix.len()], prefix);
    let other = VerificationKey::from_bytes(der[prefix.len()..].try_into().unwrap());
    let (sk, pk) = generate_signing_key([42; 32]);
    let mut rust_der = prefix;
    rust_der.extend_from_slice(pk.as_bytes());
    o.write("rust.der", &rust_der);
    let context = Context {
        application: &[1; 16],
        tenant: &[2; 16],
        collection: &[3; 16],
        document: &[4; 16],
    };
    for kind in [Kind::Data, Kind::Snapshot] {
        let h = Header {
            context,
            kind,
            epoch: 3,
            manifest: &[5; 48],
            author: &[6; 48],
            incarnation: &[7; 32],
            record_id: &[8; 32],
            logical_batch: &[9; 32],
            previous: None,
        };
        let bytes = seal(
            h,
            &ContentKey::new([10; 32]),
            b"review fixture",
            &sk,
            [11; 32],
        )
        .unwrap();
        let p = wire::parse(&bytes, context).unwrap();
        let domain = std::str::from_utf8(kind.signature_context()).unwrap();
        o.check_rust(p.signed_bytes, p.signature, domain);
        let sig = o.sign(domain);
        let encoded = wire::encode(h, p.ciphertext, &sig).unwrap();
        assert!(verify(wire::parse(&encoded, context).unwrap(), &other).is_ok());
        assert!(verify(wire::parse(&encoded, context).unwrap(), &pk).is_err());
        let sig = o.sign("wrong-domain");
        let encoded = wire::encode(h, p.ciphertext, &sig).unwrap();
        assert!(verify(wire::parse(&encoded, context).unwrap(), &other).is_err());
        println!("{domain}: both directions, wrong context, message, signature and key rejected");
    }
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("vectors/key-distribution/golden.json")).unwrap();
    for v in fixture["vectors"].as_array().unwrap() {
        let structural = unhex(v["wire_hex"].as_str().unwrap());
        let p = authority::parse(&structural).unwrap();
        let bytes = authority::sign(&p.message, &sk, [12; 32]).unwrap();
        let signed = authority::parse(&bytes).unwrap();
        let domain = format!("matters-sync/v0/{}", p.message.body.kind());
        o.check_rust(signed.signed, signed.signature, &domain);
        let sig = o.sign(&domain);
        let bytes = authority::encode(&p.message, &sig).unwrap();
        assert!(
            control_signature::verify_signature(&authority::parse(&bytes).unwrap(), &other).is_ok()
        );
        assert!(
            control_signature::verify_signature(&authority::parse(&bytes).unwrap(), &pk).is_err()
        );
        let sig = o.sign("wrong-domain");
        let bytes = authority::encode(&p.message, &sig).unwrap();
        assert!(
            control_signature::verify_signature(&authority::parse(&bytes).unwrap(), &other)
                .is_err()
        );
        println!("{domain}: both directions, wrong context, message, signature and key rejected");
    }
    let device = authority::DeviceKeys::generate([42; 32], [43; 32]).unwrap();
    let route = authority::Route {
        application: [1; 16],
        tenant: [2; 16],
        collection: [3; 16],
    };
    let challenge = [44; 32];
    let message = authority::session_bytes(&route, &device.id(), &challenge).unwrap();
    let sig = authority::sign_session(&device, &route, &challenge, [45; 32]).unwrap();
    o.check_rust(&message, &sig, authority::SESSION_LABEL);
    let sig = o.sign(authority::SESSION_LABEL);
    assert!(authority::verify_session(&other, &route, &device.id(), &challenge, &sig).is_ok());
    assert!(authority::verify_session(&other, &route, &device.id(), &[46; 32], &sig).is_err());
    let sig = o.sign("wrong-domain");
    assert!(authority::verify_session(&other, &route, &device.id(), &challenge, &sig).is_err());
    println!(
        "relay-session: both directions; wrong context, message, signature and challenge rejected"
    );
}

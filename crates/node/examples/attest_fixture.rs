//! Emit the vectors a wallet pins its own verifier, its own envelope and its
//! own viewer credential against: attestations for
//! `ui/wallet/src/lib/__tests__/attest.test.ts`, with `sealed`, sealed
//! envelopes for `sealed.test.ts`, with `viewer`, the bytes a viewer
//! credential signs for `key-proof.test.ts`, and with `recovery`, the digest a
//! seed member's assent to a recovered chain signs and the request codes that
//! carry a new set to it.
//!
//! `cargo run -p edet-node --features serve --example attest_fixture [sealed|viewer|recovery]`
//!
//! A wallet believes a figure when validators holding more than a third of the
//! voting power signed it (`edet_node::attest`), so it recomputes what each
//! validator signed and checks the signature itself; it opens what a node
//! seals to it (`edet_node::serve::sealed`); it signs every read and dry
//! run over the bytes the node verifies (`edet_node::serve::viewer_auth_message_for`);
//! and it computes the recovery it assents to itself (`recovery_digest`), as
//! it computes a transaction's digest, never taking one from whoever asks.
//! Two implementations of one digest, one envelope or one message drift, so
//! the oracle is GENERATED, as `tx_digest_fixture`'s is: `just
//! attest-fixture-check` runs this in `ci`.

use ed25519_dalek::{Signer, SigningKey};
use edet_node::attest::{
    attest_digest, recovery_digest, recovery_request_code, set_fingerprint, RecoveryRequest, MAX_RECOVERY_SET_POWER,
    RECOVERY_QR_VALIDATORS,
};
use edet_node::serve::sealed::{seal_with, x25519_public};
use edet_node::serve::{body_digest, viewer_auth_message_for};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Not the dev chain id: a length-prefixed field whose value is the default
/// would not notice a verifier that dropped it.
const CHAIN: &str = "edet-fixture-chain";

/// One request as a validator signs it: chain, height, method, path, nonce, body.
type Asked = (&'static str, u64, &'static str, &'static str, [u8; 16], Vec<u8>);

/// One sealed envelope's inputs: chain, the recipient's Ed25519 seed, the
/// ephemeral X25519 secret, the nonce, the plaintext.
type Sealing = (&'static str, [u8; 32], [u8; 32], [u8; 24], &'static [u8]);

/// Every input varied at least once against the first vector, and a body with
/// non-ASCII bytes, so a wallet that sealed a JS string rather than the bytes
/// on the wire fails here.
const SEALINGS: [Sealing; 4] = [
    (CHAIN, [7u8; 32], [0x11; 32], [0x22; 24], br#"{"id":2,"debt":5000.0}"#),
    ("x", [7u8; 32], [0x11; 32], [0x22; 24], br#"{"id":2,"debt":5000.0}"#),
    (CHAIN, [9u8; 32], [0x33; 32], [0x44; 24], b"[]"),
    (CHAIN, [7u8; 32], [0x55; 32], [0x66; 24], "{\"note\":\"caf\u{e9} \u{1f600}\"}".as_bytes()),
];

fn sealed(s: &Sealing) -> Vec<u8> {
    let (chain, seed, eph, nonce, plaintext) = *s;
    let to = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    seal_with(chain, &to, plaintext, eph, nonce).expect("a fixture key seals")
}

/// One viewer credential's inputs: chain, method, request target, the body on
/// the wire, timestamp, nonce, the consensus key of the node it is for.
type Credential = (&'static str, &'static str, &'static str, Vec<u8>, u64, &'static str, Option<[u8; 32]>);

/// Every input varied at least once against the first vector; a body with
/// non-ASCII bytes, so a wallet that hashed a JS string rather than the bytes
/// on the wire fails here; and a SEALED body, since a credential signs the
/// envelope a submission travels in, never what it opens to.
fn credentials() -> Vec<Credential> {
    const NONCE: &str = "0123456789abcdef0123456789abcdef";
    vec![
        (CHAIN, "GET", "/whois/abc", Vec::new(), 1_700_000_000, NONCE, None),
        (CHAIN, "GET", "/members?after=500", Vec::new(), 1_700_000_000, NONCE, None),
        ("x", "GET", "/whois/abc", Vec::new(), 1_700_000_000, NONCE, None),
        (CHAIN, "GET", "/whois/abc", Vec::new(), 1_700_000_001, "fedcba9876543210fedcba9876543210", None),
        (CHAIN, "POST", "/tx/check", br#"{"tx":{"MarkExpired":{"contract":0}}}"#.to_vec(), 1_700_000_000, NONCE, None),
        (
            CHAIN,
            "POST",
            "/tx/check",
            "{\"note\":\"caf\u{e9} \u{1f600}\"}".as_bytes().to_vec(),
            1_700_000_000,
            NONCE,
            None,
        ),
        (CHAIN, "POST", "/tx/check", sealed(&SEALINGS[0]), 1_700_000_000, NONCE, None),
        (CHAIN, "GET", "/whois/abc", Vec::new(), 1_700_000_000, NONCE, Some([0xa1; 32])),
        (CHAIN, "GET", "/whois/abc", Vec::new(), 1_700_000_000, NONCE, Some([0xb2; 32])),
        (CHAIN, "POST", "/tx/check", sealed(&SEALINGS[0]), 1_700_000_000, NONCE, Some([0xa1; 32])),
    ]
}

/// One recovery assent's inputs: from chain, height, app hash, to chain, set
/// fingerprint, day, member. Height, member and the whole of the last vector
/// varied against the first, so a wallet that dropped a field or a length
/// prefix fails here.
type Assenting = (&'static str, u64, [u8; 32], &'static str, [u8; 32], u64, u64);

/// The sets a request code carries for the wallet to read back and write
/// again: one validator, powers one to eight LEB128 bytes long (the largest a
/// double holds among them), and a set handed over out of key order.
fn request_sets() -> Vec<Vec<([u8; 32], u64)>> {
    vec![
        vec![([0x5a; 32], 1)],
        vec![([0x11; 32], 127), ([0x22; 32], 128), ([0x33; 32], 16_384), ([0x44; 32], 1_000_000)],
        vec![([0x01; 32], MAX_RECOVERY_SET_POWER), ([0xfe; 32], 2_097_151)],
        vec![([0xc0; 32], 3), ([0x0c; 32], 2), ([0x60; 32], 1)],
    ]
}

const RECOVERIES: [Assenting; 4] = [
    (CHAIN, 7, [0x11; 32], "edet-fixture-chain-2", [0x22; 32], 20734, 3),
    (CHAIN, 8, [0x11; 32], "edet-fixture-chain-2", [0x22; 32], 20734, 3),
    (CHAIN, 7, [0x11; 32], "edet-fixture-chain-2", [0x22; 32], 20734, 4),
    ("x", 1 << 40, [0xa5; 32], "y", [0x5a; 32], 0, 0),
];

fn main() {
    if std::env::args().nth(1).as_deref() == Some("recovery") {
        let signer = SigningKey::from_bytes(&[7u8; 32]);
        println!("export const RECOVERY_SIGNER_SEED = '{}';", hex(&signer.to_bytes()));
        println!("export const RECOVERY_SIGNER_KEY = '{}';", hex(&signer.verifying_key().to_bytes()));
        println!("export const RECOVERY_VECTORS = [");
        for (from, height, app_hash, to, fingerprint, day, member) in RECOVERIES {
            let digest = recovery_digest(from, height, &app_hash, to, &fingerprint, day, member);
            println!(
                "    {{ from: '{from}', height: {height}, appHash: '{}', to: '{to}', fingerprint: '{}', day: {day}, member: {member}, digest: '{}', sig: '{}' }},",
                hex(&app_hash),
                hex(&fingerprint),
                hex(&digest),
                hex(&signer.sign(&digest).to_bytes())
            );
        }
        println!("];");
        println!("export const RECOVERY_QR_VALIDATORS_NODE = {RECOVERY_QR_VALIDATORS};");
        println!("export const RECOVERY_REQUEST_CODES = [");
        for (i, set) in request_sets().into_iter().enumerate() {
            let request = RecoveryRequest {
                from_chain_id: CHAIN.into(),
                height: 7 + i as u64,
                app_hash: [0x11; 32],
                to_chain_id: "edet-fixture-chain-2".into(),
                fingerprint: set_fingerprint(&set),
                set: set.clone(),
                day: 20734,
            };
            let listed: Vec<String> = request
                .set
                .iter()
                .map(|(key, power)| format!("{{ key: '{}', power: {power} }}", hex(key)))
                .collect();
            println!(
                "    {{ code: '{}', fingerprint: '{}', set: [{}] }},",
                recovery_request_code(&request),
                hex(&request.fingerprint),
                listed.join(", ")
            );
        }
        println!("];");
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("viewer") {
        let signer = SigningKey::from_bytes(&[7u8; 32]);
        println!("export const VIEWER_SIGNER_SEED = '{}';", hex(&signer.to_bytes()));
        println!("export const VIEWER_VECTORS = [");
        for (chain, method, target, body, ts, nonce, node) in credentials() {
            let message = viewer_auth_message_for(chain, node.as_ref(), method, target, &body_digest(&body), ts, nonce);
            println!(
                "    {{ chain: '{chain}', method: '{method}', target: '{target}', body: '{}', ts: {ts}, nonce: '{nonce}', node: '{}', message: '{}', sig: '{}' }},",
                hex(&body),
                node.map(|k| hex(&k)).unwrap_or_default(),
                hex(&message),
                hex(&signer.sign(&message).to_bytes())
            );
        }
        println!("];");
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("sealed") {
        println!("export const SEALED_VECTORS = [");
        for s in &SEALINGS {
            let (chain, seed, eph, nonce, plaintext) = *s;
            let to = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
            println!(
                "    {{ chain: '{chain}', seed: '{}', to: '{}', toX25519: '{}', eph: '{}', nonce: '{}', plaintext: '{}', envelope: '{}' }},",
                hex(&seed),
                hex(&to),
                hex(&x25519_public(&to).expect("a fixture key is a point")),
                hex(&eph),
                hex(&nonce),
                hex(plaintext),
                hex(&sealed(s))
            );
        }
        println!("];");
        return;
    }

    // Every field varied at least once against the first vector, a body with
    // non-ASCII bytes, so an encoder that hashed a JS string rather than the
    // bytes on the wire fails here, and a SEALED body: a validator signs the
    // envelope as it was served, and a wallet verifies before it opens.
    let vectors: Vec<Asked> = vec![
        (CHAIN, 7, "GET", "/member/2", [0x11; 16], br#"{"id":2,"backing":5000.0}"#.to_vec()),
        (CHAIN, 8, "GET", "/member/2", [0x11; 16], br#"{"id":2,"backing":5000.0}"#.to_vec()),
        (CHAIN, 7, "GET", "/members?after=500", [0x11; 16], b"[]".to_vec()),
        ("x", 7, "GET", "/network", [0xa5; 16], b"{}".to_vec()),
        (CHAIN, 1 << 40, "GET", "/member/0", [0x00; 16], "{\"note\":\"caf\u{e9} \u{1f600}\"}".as_bytes().to_vec()),
        (CHAIN, 7, "GET", "/member/2", [0x11; 16], sealed(&SEALINGS[0])),
    ];
    let signer = SigningKey::from_bytes(&[42u8; 32]);
    println!("export const SIGNER_KEY = '{}';", hex(&signer.verifying_key().to_bytes()));
    println!("export const ATTEST_VECTORS = [");
    for (chain, height, method, path, nonce, body) in vectors {
        let digest = attest_digest(chain, height, method, path, &nonce, &body);
        let sig = signer.sign(&digest).to_bytes();
        println!(
            "    {{ chain: '{chain}', height: {height}, method: '{method}', path: '{path}', nonce: '{}', body: '{}', digest: '{}', sig: '{}' }},",
            hex(&nonce),
            hex(&body),
            hex(&digest),
            hex(&sig)
        );
    }
    println!("];");

    let sets: [Vec<([u8; 32], u64)>; 3] = [
        vec![([1; 32], 1), ([2; 32], 1), ([3; 32], 1), ([4; 32], 1)],
        vec![([4; 32], 1), ([3; 32], 1), ([2; 32], 1), ([1; 32], 1)],
        vec![([9; 32], 1 << 33), ([5; 32], 7)],
    ];
    println!("export const VALSET_VECTORS = [");
    for set in sets {
        let entries: Vec<String> = set
            .iter()
            .map(|(k, p)| format!("{{ key: '{}', power: {p} }}", hex(k)))
            .collect();
        println!("    {{ set: [{}], fingerprint: '{}' }},", entries.join(", "), hex(&set_fingerprint(&set)));
    }
    println!("];");
}

//! The parsers a stranger's text reaches that are not the consensus codec:
//! a corridor partner's pages and evidence, a sealed envelope, a viewer's
//! credential.

use arbitrary::{Arbitrary, Unstructured};
use ed25519_dalek::SigningKey;

use edet_node::attest::{
    parse_nonce, parse_recovery_assent, parse_recovery_request, recovery_assent_code, recovery_request_code,
};
use edet_node::corridor::{assemble, judge_mirrors_page, judge_page, served_rate, served_set, served_unit, Answer};
use edet_node::serve::sealed::{open_with, seal_with, Envelope};
use edet_node::serve::ViewerAuthError;
use edet_state::corridor::{
    covering_page_path, height_min, mirrors_page_path, mirrors_page_path_of, page_path_of, parse_mirrors_page_path,
    parse_sends_page_path, screen_evidence, sends_page_path, signatures_hold, verify_evidence, verify_evidence_at,
    vouched_by_attesters, MirrorsPage, Quorum, SendsPage, VALIDATORS_PATH,
};
use edet_state::types::{Evidence, Key};

use crate::scene::{self, Partner, OURS, PEER};
use crate::wire::CHAIN;

/// How many parsers the first byte of the corridor target chooses among.
pub const CORRIDOR_KINDS: u8 = 17;

/// **A corridor partner's bytes**: the first byte chooses a parser, the rest is
/// what it reads.
///
/// The path parsers hold the round trip (the path built from the parts they
/// read is the path they read), the page readers agree with the struct the
/// ledger parses, and the evidence checks are held against evidence the
/// partner's keys really signed: complete (what is signed and complete passes)
/// and bound (one changed field does not).
pub fn corridor(data: &[u8]) {
    let Some((&which, rest)) = data.split_first() else { return };
    let text = String::from_utf8_lossy(rest);
    match which % CORRIDOR_KINDS {
        0 => {
            if let Some((reader, from, limit)) = parse_sends_page_path(&text) {
                let built = sends_page_path(reader, from, limit);
                assert_eq!(built, text, "a path that parsed is the path built from its parts");
                assert_eq!(parse_sends_page_path(&built), Some((reader, from, limit)), "and parses to the same parts");
            }
        }
        1 => {
            if let Some((reader, from, limit)) = parse_mirrors_page_path(&text) {
                let built = mirrors_page_path(reader, from, limit);
                assert_eq!(built, text, "a path that parsed is the path built from its parts");
                assert_eq!(
                    parse_mirrors_page_path(&built),
                    Some((reader, from, limit)),
                    "and parses to the same parts"
                );
            }
        }
        2..=5 => evidence_checks(rest),
        6 => sends_page(rest),
        7 => mirrors_page(rest),
        8 => {
            let _ = served_unit(rest, PEER);
            if let Some(chain) = named_chain(rest) {
                let _ = served_unit(rest, &chain);
            }
        }
        9 => {
            let _ = served_set(rest, PEER);
            if let Some(chain) = named_chain(rest) {
                let _ = served_set(rest, &chain);
            }
        }
        10 => {
            let _ = served_rate(rest, OURS);
            if let Some(chain) = named_row(rest) {
                let _ = served_rate(rest, &chain);
            }
        }
        11 => assembled(rest),
        12 => {
            let _ = edet_node::fuzzing::parse_attest(&text);
        }
        13 => {
            if let Some(nonce) = parse_nonce(&text) {
                // A nonce is thirty-two hex digits, and a hex digit is not a sign.
                assert!(text.bytes().all(|c| c.is_ascii_hexdigit()), "a nonce that parsed is hex: {text:?}");
                assert_eq!(parse_nonce(&hex(&nonce)), Some(nonce), "and reads back from its own hex");
            }
        }
        14 => {
            if let Some(request) = parse_recovery_request(&text) {
                let code = recovery_request_code(&request);
                assert_eq!(parse_recovery_request(&code), Some(request), "a request reads back from its own code");
            }
        }
        15 => {
            if let Some(assent) = parse_recovery_assent(&text) {
                let code = recovery_assent_code(&assent);
                assert_eq!(parse_recovery_assent(&code), Some(assent), "an assent reads back from its own code");
            }
        }
        _ => {
            if let Ok(row) = serde_json::from_slice::<edet_state::corridor::SendRow>(rest) {
                let _ = edet_node::corridor::judge_row(&row, row.day, row.day / 2);
                let _ = edet_node::corridor::judge_row(&row, row.day.saturating_add(40), row.day);
            }
            let numbers: Vec<u64> = rest
                .chunks(2)
                .map(|c| c.iter().fold(0u64, |a, &b| a << 4 ^ u64::from(b)))
                .collect();
            let mut sorted = numbers;
            sorted.sort_unstable();
            sorted.dedup();
            for (from, len) in edet_node::corridor::runs_of(&sorted) {
                assert!(len >= 1 && sorted.contains(&from), "a run starts on a number it holds");
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The chain a body says it was served by, where it says one.
fn named_chain(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    Some(v.get("chain_id")?.as_str()?.to_string())
}

/// The corridor a row says it is for, where it says one.
fn named_row(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    Some(v.get("partner")?.as_str()?.to_string())
}

/// A page of the partner's line, read as the ledger reads it and as the node's
/// service judges it: the service must take what the struct parses, when the
/// names and the stamp are right, and must say why when they are not.
fn sends_page(body: &[u8]) {
    let Ok(page) = serde_json::from_slice::<SendsPage>(body) else {
        let _ = judge_page(body, PEER, OURS, 0);
        return;
    };
    let judged = judge_page(body, &page.chain_id, &page.partner, page.from);
    if page.protocol == edet_state::codec::PROTOCOL_VERSION {
        assert_eq!(
            judged.as_ref().ok(),
            Some(&page),
            "a page the struct parses and the names match is judged as it is"
        );
    } else {
        assert!(judged.is_err(), "a page of another stamp is not read");
    }
    assert!(
        judge_page(body, &page.chain_id, &page.partner, page.from.wrapping_add(1)).is_err(),
        "and not as another page"
    );
    for row in &page.sends {
        let _ = edet_node::corridor::judge_row(row, row.day, row.day);
        let _ = edet_node::corridor::judge_row(row, row.day.saturating_add(1_000), 0);
    }
}

fn mirrors_page(body: &[u8]) {
    let Ok(page) = serde_json::from_slice::<MirrorsPage>(body) else {
        let _ = judge_mirrors_page(body, PEER, OURS, 0);
        return;
    };
    let judged = judge_mirrors_page(body, &page.chain_id, &page.partner, page.from);
    if page.protocol == edet_state::codec::PROTOCOL_VERSION {
        assert_eq!(
            judged.as_ref().ok(),
            Some(&page),
            "a page the struct parses and the names match is judged as it is"
        );
    } else {
        assert!(judged.is_err(), "a page of another stamp is not read");
    }
}

/// Evidence built from the input against the partner's recorded set: what is
/// signed and complete passes every check, and a changed field does not.
fn evidence_checks(rest: &[u8]) {
    let mut u = Unstructured::new(rest);
    let partner = scene::partner();
    let Ok(case) = Case::arbitrary(&mut u) else { return };
    let (expected, evidence) = case.evidence(&partner);
    let set = partner.set();
    let quorum = if case.two_thirds { Quorum::TwoThirds } else { Quorum::Third };

    let screened = screen_evidence(&set, &expected, &evidence, quorum);
    let signed = signatures_hold(PEER, &evidence);
    let verified = verify_evidence_at(PEER, &set, &expected, &evidence, quorum);
    // The two halves are the whole.
    assert_eq!(
        verified.is_ok(),
        screened.is_ok() && signed && height_min(&evidence).is_some(),
        "the halves are the whole"
    );
    let _ = verify_evidence(PEER, &set, &expected, &evidence);
    let _ = vouched_by_attesters(&set, &evidence);
    let _ = page_path_of(OURS, &evidence);
    let _ = mirrors_page_path_of(OURS, &evidence);
    let _ = covering_page_path(OURS, &evidence, case.n);

    // **Complete**: evidence every one of whose attestations a partner key
    // signed over exactly this path, body and nonce, at distinct keys of the
    // set holding the quorum's power, passes. The case can ask for it.
    if case.honest {
        let who: Vec<usize> = (0..partner.keys.len()).collect();
        let honest = partner.attest(&who, PEER, case.base_height, &expected, &evidence.body, evidence.nonce);
        assert!(
            verify_evidence_at(PEER, &set, &expected, &honest, Quorum::TwoThirds).is_ok(),
            "evidence the whole set signed is not accepted"
        );
        // **Bound**: change one field the signatures cover and it is refused.
        let mut changed = honest.clone();
        match case.tamper % 5 {
            0 => changed.body.push(case.tamper),
            1 => changed.nonce[usize::from(case.tamper) % 16] ^= 1,
            2 => changed.attestations[0].1 ^= 1,
            3 => changed.attestations[0].2[usize::from(case.tamper) % 64] ^= 0x80,
            _ => changed.path.push('x'),
        }
        assert!(
            verify_evidence_at(PEER, &set, &changed.path.clone(), &changed, Quorum::Third).is_err(),
            "evidence with a field changed after it was signed is accepted"
        );
    }
}

/// A case for the evidence checks, drawn from the input.
#[derive(Arbitrary, Debug)]
struct Case {
    /// Which path the ledger asks for.
    path: u8,
    from: u16,
    limit: u16,
    n: u64,
    body: Vec<u8>,
    nonce: [u8; 16],
    base_height: u64,
    /// Which partner keys attest (a mask), at heights past the base.
    who: u8,
    heights: [u8; 3],
    /// How each signature is made: from the partner's key, or arbitrary.
    forged: u8,
    wrong_path: bool,
    foreign_key: Option<Key>,
    two_thirds: bool,
    honest: bool,
    tamper: u8,
}

impl Case {
    /// The path asked for and the evidence the case carries for it.
    fn evidence(&self, partner: &Partner) -> (String, Evidence) {
        let expected = match self.path % 4 {
            0 => sends_page_path(OURS, u64::from(self.from), u64::from(self.limit)),
            1 => mirrors_page_path(OURS, u64::from(self.from), u64::from(self.limit)),
            2 => VALIDATORS_PATH.to_string(),
            _ => edet_state::corridor::UNIT_PATH.to_string(),
        };
        let path = if self.wrong_path { format!("{expected}/") } else { expected.clone() };
        let mut attestations = Vec::new();
        for i in 0..partner.keys.len() {
            if self.who >> i & 1 == 1 {
                let height = self.base_height.saturating_add(u64::from(self.heights[i]));
                let digest = edet_state::attest::attest_digest(PEER, height, "GET", &path, &self.nonce, &self.body);
                let mut signature = partner.sign(i, &digest);
                if self.forged >> i & 1 == 1 {
                    signature[usize::from(self.forged) % 64] ^= 1;
                }
                attestations.push((partner.public(i), height, signature));
            }
        }
        if let Some(key) = self.foreign_key {
            attestations.push((key, self.base_height, [0u8; 64]));
        }
        (expected, Evidence { path, body: self.body.clone(), nonce: self.nonce, attestations })
    }
}

/// `assemble` over answers the input draws: each from a partner key or a
/// stranger's, signed or not. What it assembles, the ledger's own check takes.
fn assembled(rest: &[u8]) {
    let mut u = Unstructured::new(rest);
    let partner = scene::partner();
    let set = partner.set();
    let Ok((nonce, path, picks, two_thirds)) = <([u8; 16], u8, Vec<(u8, u8, Vec<u8>, bool)>, bool)>::arbitrary(&mut u)
    else {
        return;
    };
    let path =
        if path.is_multiple_of(2) { sends_page_path(OURS, u64::from(path), 1) } else { VALIDATORS_PATH.to_string() };
    let answers: Vec<Answer> = picks
        .into_iter()
        .take(8)
        .map(|(who, height, body, signed)| {
            let height = u64::from(height);
            let i = usize::from(who) % (partner.keys.len() + 1);
            let key = if i < partner.keys.len() { partner.public(i) } else { [who; 32] };
            let digest = edet_state::attest::attest_digest(PEER, height, "GET", &path, &nonce, &body);
            let signature = if signed && i < partner.keys.len() { partner.sign(i, &digest) } else { [who; 64] };
            Answer { height, key, signature, body }
        })
        .collect();
    let quorum = if two_thirds { Quorum::TwoThirds } else { Quorum::Third };
    if let Ok(evidence) = assemble(PEER, &set, &path, &nonce, answers, quorum) {
        assert!(
            verify_evidence_at(PEER, &set, &path, &evidence, quorum).is_ok(),
            "evidence the service assembled is refused by the ledger's own check"
        );
    }
}

/// The key a pass is signed with in this target.
fn pass_signer() -> SigningKey {
    SigningKey::from_bytes(&[5u8; 32])
}

/// **A pass's bytes, as a seller's wallet is handed them** (`edet_node::pass`):
/// the parser and the verifier never panic, and what they take is what an
/// honest validator writes.
///
/// The input is read three ways: whole, as a pass; whole, as a pass signed by
/// this target's key, where one parses exactly when it verifies, a pass that
/// parses writes back to the same bytes, and its signature verifies over
/// nothing but them; and as 32 bytes of key, 64 of signature and the pass, a
/// stranger's answer, which verifies only over bytes that parse.
pub fn pass_bytes(data: &[u8]) {
    use ed25519_dalek::Signer;
    use edet_node::pass::{digest, verify, Pass};

    let signer = pass_signer();
    let key = signer.verifying_key().to_bytes();
    let signature = signer.sign(&digest(data)).to_bytes();
    match Pass::from_bytes(data) {
        Ok(pass) => {
            assert_eq!(pass.to_bytes(), data, "a pass that parses writes back to the bytes it was read from");
            assert_eq!(verify(data, &key, &signature), Ok(pass), "a pass signed by its key verifies");
            if let Some((last, rest)) = data.split_last() {
                let mut other = rest.to_vec();
                other.push(last ^ 1);
                assert!(verify(&other, &key, &signature).is_err(), "the signature binds the last byte");
            }
        }
        Err(e) => assert_eq!(verify(data, &key, &signature), Err(e), "bytes that do not parse verify as nothing"),
    }
    if data.len() >= 96 {
        let stranger: [u8; 32] = data[..32].try_into().expect("32 bytes");
        let sig: [u8; 64] = data[32..96].try_into().expect("64 bytes");
        if let Ok(pass) = verify(&data[96..], &stranger, &sig) {
            assert_eq!(Pass::from_bytes(&data[96..]), Ok(pass), "what verifies parses");
        }
    }
}

/// The key a sealed envelope is made to in this target.
fn recipient() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

/// **`open` over any bytes, and `seal` then `open` over the input's**: the
/// first never panics; the second returns the plaintext, and an envelope with
/// one byte changed in one of its fields opens to nothing.
///
/// Layout of the input: 32 bytes of ephemeral secret, 24 of nonce, a byte
/// choosing the field (six ways, the last two the top bit of a key's last
/// byte), a byte to change it by, two to place the change, and the plaintext.
pub fn sealed_open(data: &[u8]) {
    let sk = recipient();
    let to = sk.verifying_key().to_bytes();
    let _ = open_with(CHAIN, data, &sk);
    if data.len() < 60 {
        return;
    }
    let eph: [u8; 32] = data[..32].try_into().expect("32 bytes");
    let nonce: [u8; 24] = data[32..56].try_into().expect("24 bytes");
    let (field, mut by, mut place) = (data[56] % 6, data[57] % 255 + 1, u16::from_le_bytes([data[58], data[59]]));
    // Two fields name a point in a form that has an equivalent: the top bit of a
    // Montgomery coordinate is ignored by the exchange, and the sign of an
    // Edwards point leaves the same Montgomery one. Changing just that bit
    // changes the bytes and nothing the exchange reads, so the envelope's
    // binding of the bytes themselves is what must refuse it.
    if field >= 4 {
        (by, place) = (0x80, 31);
    }
    let plaintext = &data[60..];
    let sealed = seal_with(CHAIN, &to, plaintext, eph, nonce).expect("a key that is a point seals");
    assert_eq!(open_with(CHAIN, &sealed, &sk), Ok(plaintext.to_vec()), "an envelope opens to what was sealed");

    let mut envelope: Envelope = serde_json::from_slice(&sealed).expect("an envelope reads");
    let target = match field {
        0 | 5 => &mut envelope.to,
        1 | 4 => &mut envelope.epk,
        2 => &mut envelope.nonce,
        _ => &mut envelope.ciphertext,
    };
    let mut bytes: Vec<u8> = (0..target.len() / 2)
        .map(|i| u8::from_str_radix(&target[2 * i..2 * i + 2], 16).expect("hex"))
        .collect();
    let at = usize::from(place) % bytes.len();
    bytes[at] ^= by;
    *target = hex(&bytes);
    let tampered = serde_json::to_vec(&envelope).expect("an envelope writes");
    assert!(open_with(CHAIN, &tampered, &sk).is_err(), "an envelope with a changed byte opens to something");
}

/// **A viewer credential's headers**, one `name: value` to a line, through the
/// chain `serve::auth` runs, against a dev ledger and a node that holds one
/// consensus key.
///
/// The chain answers, and it answers alike twice: a credential it admitted is
/// spent, and one it refused is refused again for the same reason.
pub fn viewer_credential(data: &[u8]) {
    let headers: Vec<(&[u8], &[u8])> = data
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let at = line.iter().position(|&b| b == b':')?;
            let (name, value) = (&line[..at], &line[at + 1..]);
            let value = value.strip_prefix(b" ").unwrap_or(value);
            Some((name, value))
        })
        .collect();
    let [first, second] = edet_node::fuzzing::viewer_credential(
        scene::dev_state(),
        Some(scene::dev_node_key()),
        &headers,
        scene::CREDENTIAL_METHOD,
        scene::CREDENTIAL_TARGET,
        b"",
        scene::CREDENTIAL_NOW,
    );
    match first {
        Ok(_) | Err(ViewerAuthError::UnattributedKey(_)) => {
            assert_eq!(second, Err(ViewerAuthError::Replayed), "a credential the node admitted is spent");
        }
        refused => assert_eq!(second, refused, "a refusal is the same twice"),
    }
}

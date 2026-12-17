//! **The signature verdicts consensus rests on, pinned.**
//!
//! Every node must accept and refuse the same signatures, so a bump of
//! `ed25519-dalek` must not move a verdict. The ledger checks a consensus key's
//! proof with `verify_strict` (`possession`, `corridor::evidence`); the node
//! checks transactions and votes with `Verifier::verify` (`block`,
//! `engine_context`). One vector of each verdict class: honest, malleated
//! (`S + L`, high bits), small-order key and nonce (the "any message" forgery
//! plain `verify` accepts and `verify_strict` refuses), mixed-order key and
//! nonce, non-canonical encodings, and garbage.
//!
//! Computed by a differential of ed25519-dalek 2.2.0 against 3.0.0 over 3,926
//! such inputs, on which the two agreed everywhere; a bump that moves any
//! verdict here is a fork, not a refactor.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};

struct Vector {
    class: &'static str,
    key: &'static str,
    message: &'static str,
    signature: &'static str,
    parses: bool,
    verifies: bool,
    verifies_strict: bool,
}

const VECTORS: &[Vector] = &[
    Vector {
        class: "S + L (non-canonical S)",
        key: "98f97832674fbd630df96e0a42ccf327ef6549f3766fac37ff4a469675a9ad97",
        message: "24c180d98c076a399893ce3e38aef6d9d84a627cb6680fcd9eefc18ae89fcd40",
        signature: "3a9999ff25e3acc771512d72f90b0bfaf518be337822e400aa33bba53d94527d01d9c3e8a43b2fe28a6ac949db17fc203e14fe1c4bff8ceedc923996f659f61d",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "S with high bits set",
        key: "98f97832674fbd630df96e0a42ccf327ef6549f3766fac37ff4a469675a9ad97",
        message: "24c180d98c076a399893ce3e38aef6d9d84a627cb6680fcd9eefc18ae89fcd40",
        signature: "3a9999ff25e3acc771512d72f90b0bfaf518be337822e400aa33bba53d94527d1405ce8b8ad81c8ab4cdd1a6fc1d1d0c3e14fe1c4bff8ceedc923996f659f6ed",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "garbage",
        key: "d11287f0c89961bbbb76366389eb58a147eccead106882641856da3374f072dd",
        message: "0335d930760beddd529ebb7cab0cb36ae9e84c72e9e2118626daa5ecfcc23499",
        signature: "6291b778251a0d52f21040c4561e60f613e946967a406a4bba0c884d442d68e6f52ceb6050c5f4415c609405d0a7ea7b797026ad5b3cbc2904a5891620d6de01",
        parses: false,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "garbage",
        key: "328faadfda5e35ac26871ac4be071e5415343a5b8e72c05445840eec25d94b29",
        message: "8fea15261797f5dc4eb6d4dae5d979d6712ee2198c3906830eeb1c9a28e91da6",
        signature: "c448ebf78243e790382f93789b54da9dae870a3ac52fd38ebdcd6c7c99df368580d00ebbc62274b8bee1065fd107d9e5c38407afad4894c6d86b1d9fc5e31673",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "honest",
        key: "98f97832674fbd630df96e0a42ccf327ef6549f3766fac37ff4a469675a9ad97",
        message: "24c180d98c076a399893ce3e38aef6d9d84a627cb6680fcd9eefc18ae89fcd40",
        signature: "3a9999ff25e3acc771512d72f90b0bfaf518be337822e400aa33bba53d94527d1405ce8b8ad81c8ab4cdd1a6fc1d1d0c3e14fe1c4bff8ceedc923996f659f60d",
        parses: true,
        verifies: true,
        verifies_strict: true,
    },
    Vector {
        class: "honest, R bit flipped",
        key: "98f97832674fbd630df96e0a42ccf327ef6549f3766fac37ff4a469675a9ad97",
        message: "24c180d98c076a399893ce3e38aef6d9d84a627cb6680fcd9eefc18ae89fcd40",
        signature: "3b9999ff25e3acc771512d72f90b0bfaf518be337822e400aa33bba53d94527d1405ce8b8ad81c8ab4cdd1a6fc1d1d0c3e14fe1c4bff8ceedc923996f659f60d",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "honest, S bit flipped",
        key: "98f97832674fbd630df96e0a42ccf327ef6549f3766fac37ff4a469675a9ad97",
        message: "24c180d98c076a399893ce3e38aef6d9d84a627cb6680fcd9eefc18ae89fcd40",
        signature: "3a9999ff25e3acc771512d72f90b0bfaf518be337822e400aa33bba53d94527d1405ce8b8ad81c8ab5cdd1a6fc1d1d0c3e14fe1c4bff8ceedc923996f659f60d",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "honest, message changed",
        key: "98f97832674fbd630df96e0a42ccf327ef6549f3766fac37ff4a469675a9ad97",
        message: "25c180d98c076a399893ce3e38aef6d9d84a627cb6680fcd9eefc18ae89fcd40",
        signature: "3a9999ff25e3acc771512d72f90b0bfaf518be337822e400aa33bba53d94527d1405ce8b8ad81c8ab4cdd1a6fc1d1d0c3e14fe1c4bff8ceedc923996f659f60d",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "mixed-order A",
        key: "9e416ae2f7f63943cf1767d2e874ee8206fd0f95015c082249a698923f291b20",
        message: "463fb2a589e7ebadd4f47c7276b5712287acf12ceb699c49083b2a226f182336",
        signature: "478cef4dec98b6d7c3cd674a93a552d5741932b1fec107fbda00e55e24a8e13afde17d8dd442395af0b449cf6e733e0bf00610120f31abbc75b023674ea05a0c",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "mixed-order A",
        key: "63417be811d154dc6d4119e180b06ea8175cc3536db9dd89e8aeb57263e94d77",
        message: "a76dddb80bf94ff367ee490fd89e62162e6d76fab777065c4a024e911efb0516",
        signature: "c2440a0d751545bb7849662010242a5e5b639418087ae1afbdd56047b6b931b00c3ad9844184a568398d411ae385b3c12b939f0c412a2c0532035b7c44281202",
        parses: true,
        verifies: true,
        verifies_strict: true,
    },
    Vector {
        class: "mixed-order A and R",
        key: "9e416ae2f7f63943cf1767d2e874ee8206fd0f95015c082249a698923f291b20",
        message: "463fb2a589e7ebadd4f47c7276b5712287acf12ceb699c49083b2a226f182336",
        signature: "6da1cfa0b4b7526711668c8e3ca0ece119c0e46dceac9f6a34528362b60af4c3ee6f564df2331b2afac3c838647de7a69911f61181c78cec706d11a59f3b9b08",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "mixed-order A and R",
        key: "63417be811d154dc6d4119e180b06ea8175cc3536db9dd89e8aeb57263e94d77",
        message: "a76dddb80bf94ff367ee490fd89e62162e6d76fab777065c4a024e911efb0516",
        signature: "c2440a0d751545bb7849662010242a5e5b639418087ae1afbdd56047b6b931b00c3ad9844184a568398d411ae385b3c12b939f0c412a2c0532035b7c44281202",
        parses: true,
        verifies: true,
        verifies_strict: true,
    },
    Vector {
        class: "mixed-order R",
        key: "b22126db9c5274fecba2945adaf0b52b2d0de710f71f4ca841f0cfbb84505227",
        message: "463fb2a589e7ebadd4f47c7276b5712287acf12ceb699c49083b2a226f182336",
        signature: "6da1cfa0b4b7526711668c8e3ca0ece119c0e46dceac9f6a34528362b60af4c36b5fe256421a4631004ac87c861c2ff901aeb62fa6189ae82a0859f9b3ce1500",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "mixed-order R",
        key: "63417be811d154dc6d4119e180b06ea8175cc3536db9dd89e8aeb57263e94d77",
        message: "a76dddb80bf94ff367ee490fd89e62162e6d76fab777065c4a024e911efb0516",
        signature: "c2440a0d751545bb7849662010242a5e5b639418087ae1afbdd56047b6b931b00c3ad9844184a568398d411ae385b3c12b939f0c412a2c0532035b7c44281202",
        parses: true,
        verifies: true,
        verifies_strict: true,
    },
    Vector {
        class: "non-canonical A",
        key: "efffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        message: "dbeb457c154f22bf22f3df16f8a442775f0b42d38bf703fa0c05483d03653c74",
        signature: "e9ee74b8e1fa5184a9cb2b9af046598fabd671eb423dfc7bad1e3801fc3b213d08bbc139b4c7199d8cff71264e14f5e26d0788b25ad636a293125a1531904605",
        parses: false,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "non-canonical A",
        key: "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        message: "80e1888bb5920f07a3f70010b1d1632f4505a3c49774e22d53e3c4951af26f6e",
        signature: "80ea6054df2f48bf30868c8e9621ee20d79ce1c1337a5e99bd85bc2a1a6f36294db8e8a053f56f8125f845e8cb4dec145c2c90870b2ea16f7574b3b7b2a0ef03",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "non-canonical A, S = 0, R = A",
        key: "efffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        message: "dbeb457c154f22bf22f3df16f8a442775f0b42d38bf703fa0c05483d03653c74",
        signature: "efffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f0000000000000000000000000000000000000000000000000000000000000000",
        parses: false,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "non-canonical A, S = 0, R = A",
        key: "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        message: "80e1888bb5920f07a3f70010b1d1632f4505a3c49774e22d53e3c4951af26f6e",
        signature: "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f0000000000000000000000000000000000000000000000000000000000000000",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "non-canonical R",
        key: "f64ed925442fca3c58af915a799a0b09750d2e28570dc9ab25fcdf5bfe21986a",
        message: "80e1888bb5920f07a3f70010b1d1632f4505a3c49774e22d53e3c4951af26f6e",
        signature: "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f4db8e8a053f56f8125f845e8cb4dec145c2c90870b2ea16f7574b3b7b2a0ef03",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "small-order A and R, S = 0",
        key: "0100000000000000000000000000000000000000000000000000000000000000",
        message: "34e167b3a8e9c16ffb1c6ea139e5cc6953b250bfd77d0e779349fb577ae57b13",
        signature: "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa0000000000000000000000000000000000000000000000000000000000000000",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "small-order A and R, S = 0",
        key: "0100000000000000000000000000000000000000000000000000000000000000",
        message: "7fda51f8b0d09c53bb2144e6df75a9e2f5edb2bc74ff46ac5a165d11eafe92b2",
        signature: "01000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        parses: true,
        verifies: true,
        verifies_strict: false,
    },
    Vector {
        class: "small-order A, S = r",
        key: "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa",
        message: "758164f05eaae989eced81cf324eaf0d6991274585056a3d2de4c45fe13a6746",
        signature: "79208c9725895a9c99c2e83707352e91fb3500c260ee796b1e559c8714f7763bec7d571addef7277f8eaf2d9144054984809c5cc87d4430935cc7bf559215a08",
        parses: true,
        verifies: false,
        verifies_strict: false,
    },
    Vector {
        class: "small-order A, S = r",
        key: "0100000000000000000000000000000000000000000000000000000000000000",
        message: "fa2777a69d7f0b5fd6732fe475942cb82741c61c322a9b57b959d5ec8c34af04",
        signature: "56ef2a58eccc5d488333f6eb0fe946b21ba9f57b00df18346d22fbba68b69b470eda95c8896838590cda27263282592bfda33dc76f52d07d9a596ef5e37cca0d",
        parses: true,
        verifies: true,
        verifies_strict: false,
    },
];

fn unhex<const N: usize>(s: &str) -> [u8; N] {
    let bytes: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    bytes.try_into().unwrap()
}

/// What bites: a dalek whose plain `verify` turns cofactored fails the
/// mixed-order rows, and one whose `verify_strict` admits a key of small order
/// fails the small-order rows.
#[test]
fn every_verdict_class_stays_where_consensus_left_it() {
    for v in VECTORS {
        let key: [u8; 32] = unhex(v.key);
        let message: Vec<u8> = (0..v.message.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&v.message[i..i + 2], 16).unwrap())
            .collect();
        let signature = Signature::from_bytes(&unhex(v.signature));
        let verifying = VerifyingKey::from_bytes(&key);
        assert_eq!(verifying.is_ok(), v.parses, "{}: the key parses", v.class);
        let Ok(verifying) = verifying else { continue };
        assert_eq!(verifying.verify(&message, &signature).is_ok(), v.verifies, "{}: verify", v.class);
        assert_eq!(
            verifying.verify_strict(&message, &signature).is_ok(),
            v.verifies_strict,
            "{}: verify_strict",
            v.class
        );
    }
}

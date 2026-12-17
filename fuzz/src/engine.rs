//! The engine's wire codec: what a peer's gossip and sync carry, and what the
//! write-ahead log reads back after a crash.

use bytes::Bytes;
use malachitebft_app_channel::app::consensus::LivenessMsg;
use malachitebft_app_channel::app::streaming::StreamMessage;
use malachitebft_app_channel::app::types::codec::Codec;
use malachitebft_app_channel::app::types::sync::{Request, Response, Status};
use malachitebft_app_channel::app::types::{ProposedValue, SignedConsensusMsg};
use malachitebft_core_types::{PolkaCertificate, ValidatorProof};

use edet_node::block::Block;
use edet_node::engine_codec::EdetCodec;
use edet_node::engine_context::{EdetContext, EdetProposalPart};

/// How many codecs the first byte chooses among.
pub const KINDS: u8 = 11;

/// **Every `Codec<T>` the engine runs over `EdetCodec`, and the stored commit
/// certificate**: the first byte chooses which, the rest is the message.
///
/// A message that decodes is written back and read again: the second writing
/// must be the first's bytes. A codec whose second reading differs from its
/// first has two values for one message, and a node that logged the first and
/// replayed it after a restart would hold the second.
pub fn engine_codec(data: &[u8]) {
    let Some((&which, rest)) = data.split_first() else { return };
    match which % KINDS {
        0 => fixed_point::<SignedConsensusMsg<EdetContext>>(rest),
        1 => fixed_point::<EdetProposalPart>(rest),
        2 => fixed_point::<StreamMessage<EdetProposalPart>>(rest),
        3 => fixed_point::<Status<EdetContext>>(rest),
        4 => fixed_point::<Request<EdetContext>>(rest),
        5 => {
            fixed_point::<Response<EdetContext>>(rest);
            // A sync answer carries blocks as bytes, which the node decodes next.
            if let Ok(Response::ValueResponse(answer)) = Codec::<Response<EdetContext>>::decode(&EdetCodec, copy(rest))
            {
                for value in &answer.values {
                    let _ = Block::decode(&value.value_bytes);
                }
            }
        }
        6 => fixed_point::<LivenessMsg<EdetContext>>(rest),
        7 => fixed_point::<PolkaCertificate<EdetContext>>(rest),
        8 => fixed_point::<ValidatorProof<EdetContext>>(rest),
        9 => fixed_point::<ProposedValue<EdetContext>>(rest),
        _ => commit_certificate(rest),
    }
}

fn copy(bytes: &[u8]) -> Bytes {
    Bytes::copy_from_slice(bytes)
}

fn fixed_point<T>(bytes: &[u8])
where
    EdetCodec: Codec<T>,
{
    let codec = EdetCodec;
    let Ok(value) = codec.decode(copy(bytes)) else { return };
    let first = codec
        .encode(&value)
        .unwrap_or_else(|e| panic!("a message that decoded does not encode: {e}"));
    let again: T = codec
        .decode(first.clone())
        .unwrap_or_else(|e| panic!("what the codec wrote does not read back: {e}"));
    let second = codec
        .encode(&again)
        .unwrap_or_else(|e| panic!("a message that decoded does not encode: {e}"));
    assert_eq!(first, second, "the second writing of a message differs from the first");
}

fn commit_certificate(bytes: &[u8]) {
    let Ok(first) = edet_node::fuzzing::commit_certificate(bytes) else { return };
    let second = edet_node::fuzzing::commit_certificate(&first).expect("what the store wrote reads back");
    assert_eq!(first, second, "the second writing of a stored certificate differs from the first");
}

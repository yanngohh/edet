/**
 * The key-addressed viewer credential, cross-pinned against the node.
 *
 * This is the only credential onboarding can present — a device restoring
 * from a phrase, or waiting to be admitted, holds a key and no member id, so
 * the id-addressed header is not available to it. If
 * the two sides ever disagree about the signed bytes, onboarding stops
 * working entirely, and it fails as an opaque `forbidden` rather than as
 * anything that points at the message format. Hence a fixed vector.
 *
 * Pinned against `crates/node/src/serve/auth.rs::viewer_auth_message`, i.e.
 * `"edet-view-v5\n<chain>\n<node key hex or empty>\n<METHOD> <path?query>\n<sha256(body) hex>\n<unix_secs>\n<nonce hex>"`,
 * signed directly with Ed25519 (no separate digest step — Ed25519 hashes
 * internally), by vectors the node GENERATES (`attest_fixture viewer`, held
 * here by `just attest-fixture-check`): every input varied once, a body with
 * non-ASCII bytes and a sealed envelope among them. The three spelled out as
 * text below are spelled out on the node's side too
 * (`the_signed_message_is_pinned_byte_for_byte`), so the format reads at a
 * glance.
 *
 * The nonce is the half that makes the credential single-use: the node admits
 * each verified signature once inside its window, and Ed25519 is
 * deterministic, so two honest reads of one path in one second would otherwise
 * be one credential.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import * as ed from '@noble/ed25519';

import { keyProof, viewerAuthMessage, viewerChain, viewerChainFor } from '../viewer';
import { bytesToHex, derivePublicKey, hexToBytes, signDigest } from '../crypto';

// --------------------------------- fixtures from the Rust implementation ----

export const VIEWER_SIGNER_SEED = '0707070707070707070707070707070707070707070707070707070707070707';
export const VIEWER_VECTORS = [
    { chain: 'edet-fixture-chain', method: 'GET', target: '/whois/abc', body: '', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: '', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a0a474554202f77686f69732f6162630a653362306334343239386663316331343961666266346338393936666239323432376165343165343634396239333463613439353939316237383532623835350a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: '272509811bace1289a9a2f624714989ea4bd0b934257da56aa528039a73a6584ad376e41a39a5813890719b3c6824646187787fd53778889388edde54c99e500' },
    { chain: 'edet-fixture-chain', method: 'GET', target: '/members?after=500', body: '', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: '', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a0a474554202f6d656d626572733f61667465723d3530300a653362306334343239386663316331343961666266346338393936666239323432376165343165343634396239333463613439353939316237383532623835350a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: '6d4cc207fed0fcf55f2b4865d750e114c067a165238744470989ac9cca47033c8dd9fc193ff525c178cf4a3f37914d16dc66b197684caaa70e6c807fdf00a500' },
    { chain: 'x', method: 'GET', target: '/whois/abc', body: '', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: '', message: '656465742d766965772d76350a780a0a474554202f77686f69732f6162630a653362306334343239386663316331343961666266346338393936666239323432376165343165343634396239333463613439353939316237383532623835350a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: '112cce54feab97e58dc9d5fe06df303373a1e6725d164ca03ec4f5e5caea0b02f7604f33a2bca070cfbbb2f9152104728f76630d05b581c662a3be49ead7370d' },
    { chain: 'edet-fixture-chain', method: 'GET', target: '/whois/abc', body: '', ts: 1700000001, nonce: 'fedcba9876543210fedcba9876543210', node: '', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a0a474554202f77686f69732f6162630a653362306334343239386663316331343961666266346338393936666239323432376165343165343634396239333463613439353939316237383532623835350a313730303030303030310a6665646362613938373635343332313066656463626139383736353433323130', sig: '18489dfe79d3daf3c067674632b30297cf2227b4f2822b4e2f6219abd8b20d39a126b8c75ab5880a33a6e6bd2c90fdf281db6b99a0badffaf6e260333d5fcf09' },
    { chain: 'edet-fixture-chain', method: 'POST', target: '/tx/check', body: '7b227478223a7b224d61726b45787069726564223a7b22636f6e7472616374223a307d7d7d', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: '', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a0a504f5354202f74782f636865636b0a363130656531363931306535306532663533653132383832613938313932336531383761633531333435663230353761333365623732666363393234363936380a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: '57b7b5be43145bef3c4fe324e0e7604fa5f743e7477b15f58b1ce8503ac0a1880f1bc513020a395c602245bb74786e5603ea3bce056735c76e3c0f3d5e15af03' },
    { chain: 'edet-fixture-chain', method: 'POST', target: '/tx/check', body: '7b226e6f7465223a22636166c3a920f09f9880227d', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: '', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a0a504f5354202f74782f636865636b0a343838373033623765616130623031333934313539383630326638623561346539393231646465323334303038323539646631393866363434326438333464610a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: 'f121a081fbb46aa2eac17b4c8c13352ca8a276756085ec25b89960d10cd97dca68b0d927d7422c93f008dda5dcb3ec7a15d4fb623a26d7146b53c0cc0708e20b' },
    { chain: 'edet-fixture-chain', method: 'POST', target: '/tx/check', body: '7b227365616c6564223a227631222c22746f223a2265613461366336336532396335323061626566353530376231333265633566393935343737366165626562653762393234323165656136393134343664323263222c2265706b223a2237623465393039626265376666653434633436356132323030333764363038656533353839376433316566393732663037663734383932636230663733663133222c226e6f6e6365223a22323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232222c22626f78223a2234373061326539643531303031633763643732663134363733393934306537623563613435633030396664306162316536373965333930663331633431313439353539613232666133626539227d', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: '', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a0a504f5354202f74782f636865636b0a663832336364336161623333633233383731363636393761613664393163346430633634656636643962313731643530623732663863343134616236393331640a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: 'f90ca4c0ded54cf49cdd2db9f7497ddce5b7084f5cc5c89dd37701c186a02ef834b97a26f10c51e1c126e698f2c219a9730aa7d9b006cff8855a6646e70e8e06' },
    { chain: 'edet-fixture-chain', method: 'GET', target: '/whois/abc', body: '', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: 'a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161310a474554202f77686f69732f6162630a653362306334343239386663316331343961666266346338393936666239323432376165343165343634396239333463613439353939316237383532623835350a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: '498fb764c8c89abef0b1cf5e30d935913a352ec2f2e661479ef924c18785511ba37db47e43809c44e2a93df05287ede4be8a7066828093406c0c223df8848b06' },
    { chain: 'edet-fixture-chain', method: 'GET', target: '/whois/abc', body: '', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: 'b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a623262326232623262326232623262326232623262326232623262326232623262326232623262326232623262326232623262326232623262326232623262320a474554202f77686f69732f6162630a653362306334343239386663316331343961666266346338393936666239323432376165343165343634396239333463613439353939316237383532623835350a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: 'e77b122445de9628727dee5b0bf62e536ef7cb39684a976709b047a39728e306eb0a04631952ea56630132bd0bc16c35fd1442fbfaf21c910fd80f049bb27707' },
    { chain: 'edet-fixture-chain', method: 'POST', target: '/tx/check', body: '7b227365616c6564223a227631222c22746f223a2265613461366336336532396335323061626566353530376231333265633566393935343737366165626562653762393234323165656136393134343664323263222c2265706b223a2237623465393039626265376666653434633436356132323030333764363038656533353839376433316566393732663037663734383932636230663733663133222c226e6f6e6365223a22323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232323232222c22626f78223a2234373061326539643531303031633763643732663134363733393934306537623563613435633030396664306162316536373965333930663331633431313439353539613232666133626539227d', ts: 1700000000, nonce: '0123456789abcdef0123456789abcdef', node: 'a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1', message: '656465742d766965772d76350a656465742d666978747572652d636861696e0a613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161316131613161310a504f5354202f74782f636865636b0a663832336364336161623333633233383731363636393761613664393163346430633634656636643962313731643530623732663863343134616236393331640a313730303030303030300a3031323334353637383961626364656630313233343536373839616263646566', sig: '7f254ed6d7c34db9404a936116e13cdd351157eddfe0bb2ecaf8623d5b0f0c731216d771dd3e393a6a5e654d6df7f083ecefb86781fb14ca5147a64350e9310f' },
];


// ---------------------------------------------------------------- the pin ----

describe('the bytes a viewer credential signs, as the node generates them', () => {
    /** Mutation that bites: hash the body's JS string, or the draft inside a
     *  sealed envelope, or leave the digest out; the vectors with a body, or
     *  every vector, stop matching. */
    it('signs every vector the node generates, byte for byte', () => {
        for (const v of VIEWER_VECTORS) {
            viewerChain.set(v.chain);
            const msg = viewerAuthMessage(v.method, v.target, hexToBytes(v.body), v.ts, v.nonce, v.node);
            expect(bytesToHex(msg)).toBe(v.message);
            expect(bytesToHex(Uint8Array.from(signDigest(msg, hexToBytes(VIEWER_SIGNER_SEED))))).toBe(v.sig);
        }
    });
});

describe('key-addressed viewer proof', () => {
    // Fixed secret, so the whole vector is reproducible.
    const secret = new Uint8Array(32).fill(7);
    const pubkey = derivePublicKey(secret);

    const NONCE = '0123456789abcdef0123456789abcdef';
    const NOTHING = new Uint8Array();
    /** SHA-256 of no bytes: what a read signs for its body. */
    const EMPTY = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855';

    beforeEach(() => viewerChain.set('edet-dev'));

    it('signs exactly the bytes the node recomputes', () => {
        viewerChain.set('edet-dev');
        expect(new TextDecoder().decode(viewerAuthMessage('GET', '/whois/abc', NOTHING, 1700000000, NONCE))).toBe(
            `edet-view-v5\nedet-dev\n\nGET /whois/abc\n${EMPTY}\n1700000000\n${NONCE}`,
        );
        // A page of a listing is signed as that page: its query is the target too.
        expect(new TextDecoder().decode(viewerAuthMessage('GET', '/members?after=500', NOTHING, 1700000000, NONCE))).toBe(
            `edet-view-v5\nedet-dev\n\nGET /members?after=500\n${EMPTY}\n1700000000\n${NONCE}`,
        );
        // A credential for a node names its consensus key on its own line.
        const node = 'a1'.repeat(32);
        expect(new TextDecoder().decode(viewerAuthMessage('GET', '/whois/abc', NOTHING, 1700000000, NONCE, node))).toBe(
            `edet-view-v5\nedet-dev\n${node}\nGET /whois/abc\n${EMPTY}\n1700000000\n${NONCE}`,
        );
        // A dry run is signed over the draft it carries.
        const draft = new TextEncoder().encode('{"draft":1}');
        expect(new TextDecoder().decode(viewerAuthMessage('POST', '/tx/check', draft, 1700000000, NONCE))).toBe(
            `edet-view-v5\nedet-dev\n\nPOST /tx/check\ne5f3c793a6f316133268c815a922eceac69fdf000aff7e0462c68f69f0903cf9\n1700000000\n${NONCE}`,
        );
    });

    it('produces a signature that verifies under the key it names', async () => {
        const ts = 1700000000;
        const path = `/whois/${bytesToHex(pubkey)}`;
        const proof = keyProof(pubkey, secret, 'GET', path, ts)!;

        // The node names the key from this header and checks the signature
        // against that key alone, so the two must agree.
        expect(proof.key).toBe(bytesToHex(pubkey));
        expect(proof.ts).toBe(ts);
        expect(proof.nonce).toMatch(/^[0-9a-f]{32}$/);
        expect(
            await ed.verifyAsync(proof.sig, viewerAuthMessage('GET', path, NOTHING, ts, proof.nonce), proof.key),
        ).toBe(true);
    });

    it('does not verify against a different path — the binding the node relies on', async () => {
        // A captured proof must not be replayable onto another endpoint; the
        // node gets that property purely from the path being inside the
        // signed bytes, so it has to actually be there.
        const ts = 1700000000;
        const proof = keyProof(pubkey, secret, 'GET', '/whois/abc', ts)!;
        expect(
            await ed.verifyAsync(proof.sig, viewerAuthMessage('GET', '/member/3', NOTHING, ts, proof.nonce), proof.key),
        ).toBe(false);
    });

    /** A key proof signs a read, which carries no body: the same request
     *  with a body is another request. */
    it('signs no body, and does not verify against one', async () => {
        const ts = 1700000000;
        const proof = keyProof(pubkey, secret, 'GET', '/whois/abc', ts)!;
        expect(
            await ed.verifyAsync(proof.sig, viewerAuthMessage('GET', '/whois/abc', NOTHING, ts, proof.nonce), proof.key),
        ).toBe(true);
        expect(
            await ed.verifyAsync(
                proof.sig,
                viewerAuthMessage('GET', '/whois/abc', new TextEncoder().encode('{}'), ts, proof.nonce),
                proof.key,
            ),
        ).toBe(false);
    });

    it('does not verify against a different timestamp', async () => {
        const proof = keyProof(pubkey, secret, 'GET', '/whois/abc', 1700000000)!;
        expect(
            await ed.verifyAsync(proof.sig, viewerAuthMessage('GET', '/whois/abc', NOTHING, 1700000001, proof.nonce), proof.key),
        ).toBe(false);
    });

    /** Two proofs over the identical read are two credentials, which is what
     *  the node's replay cache needs them to be. */
    it('mints a fresh nonce per proof, so two identical reads are two credentials', () => {
        const a = keyProof(pubkey, secret, 'GET', '/whois/abc', 1700000000)!;
        const b = keyProof(pubkey, secret, 'GET', '/whois/abc', 1700000000)!;
        expect(a.nonce).not.toBe(b.nonce);
        expect(a.sig).not.toBe(b.sig);
    });

    /**
     * **A credential binds the DECLARED chain**, as a transaction does. The
     * node's answer decides only whether this device authenticates to it:
     * a node naming another chain gets no signature at all, rather than one
     * over whatever it named.
     */
    it('signs nothing while no declared chain is confirmed', () => {
        viewerChain.set('');
        expect(keyProof(pubkey, secret, 'GET', '/whois/abc', 1700000000)).toBeUndefined();
    });
});

describe('the chain a credential binds', () => {
    it('is the declared chain when the node agrees', () => {
        expect(viewerChainFor('edet-main', 'edet-main')).toBe('edet-main');
    });

    it('is nothing when the node names another chain', () => {
        expect(viewerChainFor('edet-main', 'edet-evil')).toBe('');
    });

    it('is nothing when no chain is declared, whatever the node says', () => {
        expect(viewerChainFor(null, 'edet-main')).toBe('');
        expect(viewerChainFor('', 'edet-main')).toBe('');
    });

    it('is nothing before the node has answered', () => {
        expect(viewerChainFor('edet-main', undefined)).toBe('');
        expect(viewerChainFor('edet-main', '')).toBe('');
    });
});

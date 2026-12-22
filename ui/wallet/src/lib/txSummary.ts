/**
 * Human-readable one-liner for a raw transaction (as it appears in a
 * pending signature request). Pure: the caller supplies the translator,
 * the member-name resolver, and the number formatter so the summary is
 * localized and reactive.
 */

import { evidenceSend } from './corridor';

export interface SummaryDeps {
    t: (key: string, opts?: { values?: Record<string, any>; default?: string }) => string;
    nameOf: (id: number | null | undefined) => string;
    fmt: (n: number, decimals?: number) => string;
    /**
     * An ABSOLUTE epoch as the day it is (`lib/epoch.ts`). Supplied like the
     * others rather than imported, so this stays pure: the epoch's length is
     * the node's answer, and a summary must not reach for a store to get it.
     */
    dateOf: (epoch: number) => string;
    /**
     * The ledger's current epoch, when known. A purchase names its term in
     * epochs FROM SIGNING, so with this the summary says the day what it
     * books falls due (a request signed today books today); without it, the
     * term.
     */
    epoch?: number;
    /**
     * The network's cover horizon (`NetworkView.cover_horizon_epochs`),
     * when known. Past it the community covers none of a purchase, whatever
     * the buyer's standing, and the summary says so — it is the one fact
     * about a trade that no score of the buyer carries.
     */
    coverHorizon?: number;
    /**
     * Does this sale only net what its seller owes its buyer by IOU, moving
     * no balance? Nothing on the wire says so — the ledger reads it off the
     * book (`lib/repay.ts::netsEntirely`) — so the caller who holds the rows
     * answers it. Absent, every sale is described as a purchase.
     */
    netsEntirely?: (tx: Record<string, any>) => boolean;
    /**
     * The member reading the line, when there is one. A sale that names them
     * as buyer or seller is said to them in its own sentence ("{buyer} buys …
     * from you", "You repay … to {buyer}"): "you" dropped into the
     * third-person one read "da tu" in Italian, "bei du" in German and "what
     * you owes them" in English, and a member left out of it read their own
     * address. Absent, every party is named in the third person.
     */
    me?: number | null;
    /**
     * The KEY reading the line, where the device holds one with no account
     * yet (the pending identity): a member buying from that key names it as
     * the seller, and it read "… buys 98.50 from a new account (94e88a40…)"
     * on that very key's own Requests card. A key matches only a `Key` party;
     * a member id never does.
     */
    myKey?: Uint8Array | number[] | null;
    /**
     * **How a party named by key is called**, given its short form, where the
     * caller knows better than "a new account": with no node answering, a key
     * the device cannot match to an account may as well be a member it was
     * never told about (`components/ScannedOfferCard.svelte`). Absent, a key
     * is the newcomer this trade seats.
     */
    keyName?: (short: string) => string;
    /**
     * **What a corridor mirror pays here**, in minor units: the partner's
     * amount at this ledger's rate, as `corridor.ts::mirrorPaid` checked it
     * against the entry and `/corridors`. Absent or null where it is not
     * checked, and the line then names the partner's payment alone and says
     * the rate is not read.
     */
    mirrorPaidMinor?: number | null;
}

/**
 * **The keys a guardian recovery moves a member to**, lowercase hex, or null
 * for any other transaction. A guardian co-signing a `RotateRequest` hands
 * the member's standing and debts to whoever holds these keys, and the
 * one-line summary names only the member — so the card shows them, to be
 * read back with the member out of band (`components/RotationKeys.svelte`).
 * A key that is not 32 bytes is shown as it came, never dropped, so a
 * malformed request does not look like one with fewer keys.
 */
export function rotationKeys(tx: Record<string, any>): { member: number; keys: string[] } | null {
    const body = tx?.RotateRequest;
    if (!body || typeof body !== 'object') return null;
    const keys = Array.isArray(body.new_keys) ? body.new_keys : [];
    return {
        member: body.member,
        keys: keys.map((k: unknown) =>
            Array.isArray(k) ? k.map((b) => Number(b).toString(16).padStart(2, '0')).join('') : String(k),
        ),
    };
}

export function txSummary(tx: Record<string, any>, deps: SummaryDeps): string {
    const { t, nameOf, fmt, dateOf } = deps;
    const kind = Object.keys(tx)[0];
    const b = tx[kind] ?? {};
    /**
     * Name a PARTY. A trade may name a counterparty by key — the
     * newcomer this very trade will seat — and there is no member to look up
     * for somebody the ledger has not met yet, so they are named as what they
     * are. A summary that silently rendered them as an id would be describing
     * a different transaction than the one being signed.
     */
    const partyName = (p: any): string => {
        if (p && typeof p === 'object' && 'Key' in p) {
            const hex = (p.Key as number[]).map((x) => x.toString(16).padStart(2, '0')).join('');
            const key = `${hex.slice(0, 8)}…`;
            if (deps.keyName) return deps.keyName(key);
            return t('txkind.newAccount', { values: { key }, default: `a new account (${key})` });
        }
        return nameOf(p && typeof p === 'object' && 'Member' in p ? p.Member : p);
    };
    /**
     * When a trade falls due: the day, where the current epoch is known, and
     * the term otherwise. One phrase, carried into the trade's sentence, so a
     * summary never omits the date a signature commits somebody to.
     */
    const dueOf = (maturity: number): string => {
        const m = typeof maturity === 'number' && Number.isFinite(maturity) ? maturity : NaN;
        if (typeof deps.epoch === 'number' && Number.isFinite(deps.epoch) && Number.isFinite(m)) {
            const date = dateOf(deps.epoch + m);
            return t('txkind.dueOn', { values: { date }, default: `due ${date}` });
        }
        return t('txkind.dueIn', { values: { epochs: maturity }, default: `due ${maturity} days after signing` });
    };
    /** " — uncovered by its term", where the term is past the cover horizon. */
    const termFlag = (maturity: number): string => {
        const h = deps.coverHorizon;
        if (typeof h !== 'number' || !Number.isFinite(h) || !(maturity > h)) return '';
        return ` — ${t('txkind.uncoveredByTerm', {
            values: { horizon: h },
            default: `the community covers none of it: it falls due past the ${h} days it covers`,
        })}`;
    };
    /**
     * " — with an arbitration panel …", where the trade pins one. The panel is
     * a remedy the SELLER owes if it rules against them, so a line that
     * summarised a purchase carrying one without saying so described a
     * different obligation from the one being signed.
     */
    const panelOf = (arb: any): string => {
        if (!arb || typeof arb !== 'object') return '';
        const count = Array.isArray(arb.arbiters) ? arb.arbiters.length : 0;
        return ` — ${t('txkind.withPanel', {
            values: { quorum: arb.quorum, count, cap: fmt(arb.award_cap), window: arb.window_epochs },
            default: `with an arbitration panel: ${arb.quorum} of ${count} must attest within ${arb.window_epochs} days of signing, award ceiling ${fmt(arb.award_cap)}`,
        })}`;
    };
    /** Is this party the one reading the line? A member by its id; a key with
     *  no account yet by its bytes. A key is never a member. */
    const isMe = (p: any): boolean => {
        if (p && typeof p === 'object' && 'Key' in p) {
            const mine = deps.myKey;
            const theirs = p.Key as number[];
            return !!mine && Array.isArray(theirs) && mine.length === theirs.length && theirs.every((b, i) => b === mine[i]);
        }
        if (deps.me === null || deps.me === undefined) return false;
        const id = p && typeof p === 'object' ? ('Member' in p ? p.Member : null) : p;
        return id === deps.me;
    };
    switch (kind) {
        case 'Sale': {
            const seller = partyName(b.seller);
            const buyer = partyName(b.buyer);
            const amount = fmt(b.amount);
            const byMe = isMe(b.buyer);
            const fromMe = isMe(b.seller);
            // A sale that only nets (`sale::repays`, or a part payment that
            // still moves no balance): the whole amount comes off what the
            // seller owes the buyer by IOU, due-date first — so there is no
            // payment, date or term to state, and "purchase of" alone would
            // describe one.
            if (deps.netsEntirely?.(tx)) {
                const line = fromMe
                    ? t('txkind.repayByYou', {
                          values: { buyer, amount },
                          default: `You pay down ${amount} owed to ${buyer} by selling to them, earliest due first; no negative debt moves and nothing is booked`,
                      })
                    : byMe
                      ? t('txkind.repayToYou', {
                            values: { seller, amount },
                            default: `${seller} pays down ${amount} owed to you by selling to you, earliest due first; no negative debt moves and nothing is booked`,
                        })
                      : t('txkind.repay', {
                            values: { seller, buyer, amount },
                            default: `${seller} pays down ${amount} owed to ${buyer} by selling to them, earliest due first; no negative debt moves and nothing is booked`,
                        });
                return line + panelOf(b.arb);
            }
            // A purchase (`sale::sale`): the buyer pays the seller at once —
            // netting, balance, the community's cover, and past it an IOU the
            // seller holds — and whatever it books falls due on this date. A
            // purchase sent with no term books nothing: the ledger refuses it
            // unless netting and the buyer's balance pay it whole.
            if (b.maturity_epochs === 0) {
                const line = byMe
                    ? t('txkind.salePaidByYou', {
                          values: { seller, amount },
                          default: `You buy ${amount} from ${seller}, paid in full from what ${seller} owes you and your negative debt — refused if those do not reach`,
                      })
                    : fromMe
                      ? t('txkind.salePaidFromYou', {
                            values: { buyer, amount },
                            default: `${buyer} buys ${amount} from you, paid in full from what you owe them and their negative debt — refused if those do not reach`,
                        })
                      : t('txkind.salePaid', {
                            values: { seller, buyer, amount },
                            default: `${buyer} buys ${amount} from ${seller}, paid in full from what ${seller} owes them and their negative debt — refused if those do not reach`,
                        });
                return line + panelOf(b.arb);
            }
            const due = dueOf(b.maturity_epochs);
            const line = byMe
                ? t('txkind.saleByYou', {
                      values: { seller, amount, due },
                      default: `You buy ${amount} from ${seller}; what ${seller} owes you and your negative debt do not pay, you owe, ${due}`,
                  })
                : fromMe
                  ? t('txkind.saleFromYou', {
                        values: { buyer, amount, due },
                        default: `${buyer} buys ${amount} from you; what you owe the buyer and the buyer's negative debt do not pay is owed, ${due}`,
                    })
                  : t('txkind.sale', {
                        values: { seller, buyer, amount, due },
                        default: `${buyer} buys ${amount} from ${seller}; what ${seller} owes the buyer and the buyer's negative debt do not pay is owed, ${due}`,
                    });
            return line + panelOf(b.arb) + termFlag(b.maturity_epochs);
        }
        case 'CorridorMirror': {
            // The partner's send is what its evidence says, and the evidence
            // is what the signature covers: the sender and the amount are read
            // off the row of its number on the partner's page, never from
            // anything the node adds beside it.
            const sent = evidenceSend(b.evidence, b.n);
            if (sent === null) {
                return t('txkind.corridorMirrorUnreadable', {
                    values: { partner: b.partner },
                    default: `A payment from ${b.partner} through the corridor, whose evidence this device cannot read`,
                });
            }
            const amount = fmt(sent.amount_minor / 100);
            const sender = t('txkind.corridorSender', {
                values: { member: sent.sender, partner: b.partner },
                default: `member ${sent.sender} of ${b.partner}`,
            });
            const partner = b.partner;
            const due = dueOf(b.maturity_epochs);
            // **A payment the partner forwarded from another community** names
            // where it came from, never the sender row on the partner, which
            // is the partner's own corridor row and nobody's name.
            const origin = sent.forwarded_from?.partner;
            const forwarded = typeof origin === 'string';
            // **What it pays HERE is the partner's amount at this ledger's
            // rate**, checked by the caller against the entry and the rate
            // (`corridor.ts::mirrorPaid`); unchecked, the line says the
            // payment in the partner's units and that the rate is not read.
            const paidMinor = deps.mirrorPaidMinor;
            if (typeof paidMinor !== 'number' || !Number.isSafeInteger(paidMinor) || paidMinor < 0) {
                return forwarded
                    ? t('txkind.corridorMirrorForwardedUnpriced', {
                          values: { amount, partner, origin },
                          default: `A payment of ${amount} ${partner} units forwarded by ${partner} from ${origin} through the corridor, paid here at this community's rate, which this device has not read`,
                      })
                    : t('txkind.corridorMirrorUnpriced', {
                          values: { amount, partner, sender },
                          default: `A payment of ${amount} ${partner} units by ${sender} through the corridor, paid here at this community's rate, which this device has not read`,
                      });
            }
            const paid = fmt(paidMinor / 100);
            // The corridor row is the buyer: what its balance and cover do not
            // pay at once is an IOU it owes the beneficiary (the payment line
            // below the summary says how much, from the row's own figures).
            if (forwarded) {
                return (
                    (isMe(b.seller)
                        ? t('txkind.corridorMirrorForwardedToYou', {
                              values: { paid, amount, partner, origin, due },
                              default: `You are paid ${paid} for a payment of ${amount} ${partner} units forwarded by ${partner} from ${origin}, at this community's rate; what the corridor's negative debt and cover do not pay is an IOU it owes you, ${due}`,
                          })
                        : t('txkind.corridorMirrorForwarded', {
                              values: { paid, amount, partner, origin, seller: partyName(b.seller), due },
                              default: `${partyName(b.seller)} is paid ${paid} for a payment of ${amount} ${partner} units forwarded by ${partner} from ${origin}, at this community's rate; what the corridor's negative debt and cover do not pay is an IOU it owes them, ${due}`,
                          })) + termFlag(b.maturity_epochs)
                );
            }
            return (
                (isMe(b.seller)
                    ? t('txkind.corridorMirrorToYou', {
                          values: { paid, amount, partner, sender, due },
                          default: `You are paid ${paid} for a payment of ${amount} ${partner} units by ${sender}, at this community's rate; what the corridor's negative debt and cover do not pay is an IOU it owes you, ${due}`,
                      })
                    : t('txkind.corridorMirror', {
                          values: { paid, amount, partner, sender, seller: partyName(b.seller), due },
                          default: `${partyName(b.seller)} is paid ${paid} for a payment of ${amount} ${partner} units by ${sender}, at this community's rate; what the corridor's negative debt and cover do not pay is an IOU it owes them, ${due}`,
                      })) + termFlag(b.maturity_epochs)
            );
        }
        case 'CorridorSend': {
            // A routed send names where it is paid and the way it takes there.
            const route: string[] = Array.isArray(b.route) ? b.route : [];
            if (route.length > 0) {
                const chain = route[route.length - 1];
                const via = [b.partner, ...route.slice(0, -1)].join(', ');
                return t('txkind.corridorSendRouted', {
                    values: { amount: fmt(b.amount), chain, via },
                    default: `Send ${fmt(b.amount)} to ${chain} through ${via}`,
                });
            }
            return t('txkind.corridorSend', {
                values: { amount: fmt(b.amount), partner: b.partner },
                default: `Send ${fmt(b.amount)} through the corridor to ${b.partner}`,
            });
        }
        case 'CorridorForward':
            // A hub's crank, signed by nobody: the partner's send carried on
            // through this ledger's corridor to the next chain of its route.
            return t('txkind.corridorForward', {
                values: { partner: b.partner, n: b.n },
                default: `Forward payment #${b.n} from ${b.partner} on to the next community of its route`,
            });
        case 'Extend':
            return t('txkind.extend', {
                values: { contract: b.contract, date: dateOf(b.new_maturity_epoch) },
                default: `Extend contract #${b.contract} to ${dateOf(b.new_maturity_epoch)}`,
            });
        case 'MarkExpired':
            return t('txkind.markExpired', {
                values: { contract: b.contract },
                default: `Mark contract #${b.contract} as defaulted`,
            });
        case 'ArbAttest':
            return t('txkind.arbAttest', {
                values: { contract: b.contract, arbiter: nameOf(b.arbiter), amount: fmt(b.amount) },
                default: `${nameOf(b.arbiter)} attests ${fmt(b.amount)} on contract #${b.contract}`,
            });
        case 'DeclareSeed':
            // One direction only: a declaration can be lowered or withdrawn
            // through this door and never raised (a seed rises by a
            // ceremony alone), so the sentence says lower — a member must not
            // read it as taking a liability on.
            return (b as { seed?: number }).seed === 0
                ? t('txkind.withdrawSeed', { default: 'Withdraw seed' })
                : t('txkind.declareSeed', {
                      values: { amount: fmt((b as { seed?: number }).seed ?? 0) },
                      default: `Lower seed to ${fmt((b as { seed?: number }).seed ?? 0)}`,
                  });
        case 'SetConsensusKey':
            return b.key === null || b.key === undefined
                ? t('txkind.retireConsensusKey', {
                      values: { member: nameOf(b.member) },
                      default: `Retire ${nameOf(b.member)}'s validator key`,
                  })
                : t('txkind.setConsensusKey', {
                      values: { member: nameOf(b.member) },
                      default: `Register ${nameOf(b.member)}'s validator key`,
                  });
        case 'Exit':
            return t('txkind.exit', {
                values: { member: nameOf(b.member) },
                default: `${nameOf(b.member)} asks to leave the community, or leaves once the wait is over`,
            });
        case 'Stay':
            return t('txkind.stay', {
                values: { member: nameOf(b.member) },
                default: `${nameOf(b.member)} stays in the community, calling off leaving`,
            });
        case 'RegisterGuardians':
            return t('txkind.registerGuardians', {
                values: { member: nameOf(b.member), count: (b.guardians ?? []).length, threshold: b.threshold },
                default: `Register ${(b.guardians ?? []).length} guardians (threshold ${b.threshold}) for ${nameOf(b.member)}`,
            });
        case 'RotateRequest':
            return t('txkind.rotateRequest', {
                values: { member: nameOf(b.member) },
                default: `Move ${nameOf(b.member)}'s account to a new key (by guardians)`,
            });
        case 'RotateVeto':
            return t('txkind.rotateVeto', {
                values: { member: nameOf(b.member) },
                default: `Veto the pending key rotation of ${nameOf(b.member)}`,
            });
        case 'RotateFinalize':
            return t('txkind.rotateFinalize', {
                values: { member: nameOf(b.member) },
                default: `Finalize the key rotation of ${nameOf(b.member)}`,
            });
        case 'ListBeneficiaries':
            return t('txkind.listBeneficiaries', {
                values: { supporter: nameOf(b.supporter), count: (b.entries ?? []).length },
                default: `${nameOf(b.supporter)} lists who takes a share of its sales; beneficiaries: ${(b.entries ?? []).length}`,
            });
        case 'Propose':
            return t('txkind.propose', {
                values: { author: nameOf(b.author) },
                default: `${nameOf(b.author)} opens a governance proposal`,
            });
        case 'Assent':
            return t('txkind.assent', {
                values: { proposal: b.proposal },
                default: `Assent to proposal #${b.proposal}`,
            });
        default:
            return kind;
    }
}

/** Whether this member's standing carries one more account. */
import { describe, expect, it } from 'vitest';
import { canSeat, ownSeatNow, seatBlocker, seatsLeft, seatsNow, seatsWaiting, seatUnit } from '../seats';
import type { OperationBondView } from '../api';

// Work headroom well above the unit, so a case reads the seat reach alone
// unless it says otherwise.
const bond = (seat_reach: number, unit = 10, headroom = 100): OperationBondView =>
    ({ encumbered: 0, headroom, unit, free_remaining: 0, saturated_epochs: 0, seat_reach, established: true, seat_slot: false }) as any;

describe('seats', () => {
    it('is the reach over the unit, floored', () => {
        expect(seatsLeft(bond(35))).toBe(3);
        expect(seatsLeft(bond(9.99))).toBe(0);
        expect(seatsLeft(bond(0))).toBe(0);
    });
    it('adds the rows a member can seat on its buyers\' reach', () => {
        // A seller who only sells: no reach of its own, two buyers who owe it.
        expect(seatsLeft({ ...bond(0), seats_drawable: 2 })).toBe(2);
        expect(seatsLeft({ ...bond(35), seats_drawable: 1 })).toBe(4);
        expect(canSeat({ ...bond(0), seats_drawable: 1 })).toBe(true);
    });
    it('is unknown, not zero, without a position or a unit', () => {
        expect(seatsLeft(undefined)).toBeNull();
        expect(seatsLeft(null)).toBeNull();
        expect(seatsLeft(bond(35, 0))).toBeNull();
    });
    it('names which budget blocks, where one does', () => {
        // Ten seats of reach and no headroom for the work bond: the reach
        // carries 10, and nothing opens today.
        expect(seatBlocker(bond(100, 10, 0))).toBe('headroom');
        // No reach at all: the count is zero, and the seat is what is missing.
        expect(seatBlocker(bond(0, 10, 100))).toBe('reach');
        expect(seatBlocker(bond(9.5, 10, 0))).toBe('reach');
        // A buyer's reach carries one: nothing blocks.
        expect(seatBlocker({ ...bond(0, 10, 0), seats_drawable: 1 })).toBeNull();
        expect(seatBlocker(bond(100))).toBeNull();
        expect(seatBlocker(undefined)).toBeNull();
        expect(seatBlocker(bond(35, 0))).toBeNull();
    });
    it('blocks only a position KNOWN to carry nothing', () => {
        expect(canSeat(bond(10))).toBe(true);
        expect(canSeat(bond(9.5))).toBe(false);
        expect(canSeat(undefined)).toBe(true);
    });

    /**
     * **The gate asks both budgets of one member** (`bond::due_with_cache`):
     * a seat on their reach AND the work bond on their headroom. Reach with no
     * headroom sponsors nothing, and the trade is refused `ET-BND-001` — the
     * refusal that arms forfeiture — after the invitation went out.
     */
    it('does not count a seat of its own while the work bond does not fit', () => {
        const shortOfBond = bond(35, 10, 9.99);
        expect(ownSeatNow(shortOfBond)).toBe(false);
        expect(canSeat(shortOfBond)).toBe(false);
        // Exactly the bond is enough, on the minor grid the gate charges in.
        expect(ownSeatNow(bond(35, 10, 10))).toBe(true);
        expect(canSeat(bond(35, 10, 10))).toBe(true);
        // A buyer who can carry it still seats: the gate draws on them.
        expect(canSeat({ ...shortOfBond, seats_drawable: 1 })).toBe(true);
    });

    /**
     * **A seat is priced by the SEAT unit** (`SeatFraction × v_base`), a dial
     * apart from the bond unit that prices writes: read over the bond unit,
     * a vote halving the seat fraction would show a member half the newcomers
     * the ledger seats on them, and one raising the bond fraction would show
     * seats the ledger never moved.
     */
    it('divides the reach by the seat unit, never the bond unit', () => {
        const split = { ...bond(35, 10), seat_unit: 5 };
        expect(seatUnit(split)).toBe(5);
        expect(seatsLeft(split)).toBe(7);
        // A seat of its own below one bond unit of reach: the work bond is
        // asked of the headroom, the seat of the reach, each in its own unit.
        const small = { ...bond(7, 10, 10), seat_unit: 5 };
        expect(ownSeatNow(small)).toBe(true);
        expect(canSeat(small)).toBe(true);
        expect(seatBlocker(small)).toBeNull();
        // Raising the bond leaves the seats where they were.
        expect(seatsLeft({ ...bond(35, 20), seat_unit: 5 })).toBe(7);
    });

    it('reads the bond unit only from a node that serves no seat unit, and a zero as unknown', () => {
        expect(seatUnit(bond(35, 10))).toBe(10);
        expect(seatsLeft({ ...bond(35, 10), seat_unit: 0 })).toBeNull();
        expect(canSeat({ ...bond(35, 10), seat_unit: 0 })).toBe(true);
    });

    /**
     * **The count is what can be brought in now** (`seatsNow`): a default
     * holds none of the seat reach, but its debt takes the headroom the bond
     * beside a seat is paid from, so the ledger refuses every seat of the
     * member's own (`ET-BND-001`) and only its buyers' reach carries one. The
     * two members of a walk on the dev chain: an invited newcomer in default
     * (capacity 0.00, its reach the guarantee of 50.00, nothing owed to it),
     * which read 5; and its inviter, also in default but with headroom for
     * the bond and the newcomer owing it, which read 8 and seats them. The
     * seats that wait are said once, in the help (`seatsWaiting`).
     *
     * Mutation that bites: count the own seats in `seatsNow` whatever the
     * headroom; the newcomer reads 5 again.
     */
    it('counts no seat of its own while what it owes leaves nothing for the bond', () => {
        const newcomer = { ...bond(50, 10, 0), seat_unit: 10, seats_drawable: 0 };
        expect(seatsLeft(newcomer)).toBe(5);
        expect(seatsNow(newcomer)).toBe(0);
        expect(seatsWaiting(newcomer)).toBe(5);
        expect(seatBlocker(newcomer)).toBe('headroom');

        const inviter = { ...bond(75, 10, 37.27), seat_unit: 10, seats_drawable: 1 };
        expect(seatsNow(inviter)).toBe(8);
        expect(seatsWaiting(inviter)).toBe(0);
    });

    it('counts what its buyers carry while its own seats wait', () => {
        // In default with 0.39 of headroom: seven of its own wait, one is
        // carried by a member who owes it, and that one opens.
        const defaulter = { ...bond(70, 10, 0.39), seat_unit: 10, seats_drawable: 1 };
        expect(seatsLeft(defaulter)).toBe(8);
        expect(seatsNow(defaulter)).toBe(1);
        expect(seatsWaiting(defaulter)).toBe(7);
        expect(seatBlocker(defaulter)).toBeNull();
        expect(seatsNow(undefined)).toBeNull();
        expect(seatsWaiting(undefined)).toBe(0);
        expect(seatsNow({ ...bond(35, 10), seat_unit: 0 })).toBeNull();
    });

    /** **A balance seats nobody**: negative debt counts toward the write
     *  headroom, never toward the seed's reach a seat is held on. */
    it('opens no seat on headroom a balance gives', () => {
        const seller = { ...bond(0, 10, 500), seat_unit: 5 };
        expect(seatsLeft(seller)).toBe(0);
        expect(canSeat(seller)).toBe(false);
        expect(seatBlocker(seller)).toBe('reach');
    });
});

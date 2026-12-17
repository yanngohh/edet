/**
 * **Whose key a held secret is, by the ledger** — the one question
 * `actors.ts::heldSecret` asks of the member list `node.ts` owns. It lives in
 * its own module so neither of the two imports the other: `node.ts` already
 * imports `actors.ts`, and a check passed through either would make a cycle.
 *
 * `true` or `false` when the ledger says, `null` while it is not known (the
 * list has not loaded, or left the row out).
 */
export type MemberKeyCheck = (id: number, publicKeyHex: string) => boolean | null;

let check: MemberKeyCheck = () => null;

/** Wire the ledger's answer (`node.ts`). */
export function setMemberKeyCheck(next: MemberKeyCheck): void {
    check = next;
}

/** Is `publicKeyHex` one of member `id`'s keys, as far as the ledger says? */
export function isMemberKey(id: number, publicKeyHex: string): boolean | null {
    return check(id, publicKeyHex);
}

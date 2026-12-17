# The edet paper, in brief

What a person who has read the paper retains of it. Written from
`paper/sections/*.tex` — position, model, medium, standing, stability, recourse,
governance, security, economics, adoption, provision — and carrying their claims, not
new ones. It stands in for those sections in what a paper-reading person is told,
because the sections themselves are tens of thousands of tokens on every turn of a
life. Where this and the paper disagree, the paper is right.

## What it is

A clearing medium for a community of mutual producers: people and enterprises who buy
from one another often enough to clear obligations against each other instead of
settling each one in national currency. A member's **debt** is one signed number:
above zero what they owe, below zero a **negative debt** — what the community owes the
member in kind, spendable with any member. Nobody issues it, nothing redeems it and it earns
nothing, and it keeps its value until it is spent, save that the community's reserve, and then its
holders in the levy's order, lend those who stood behind a default their share of it left
unpaid for two terms, and are paid back as they sell, and that held past its day it may carry a
covered debt falling due unpaid for a term. What a member accumulates beyond that is **capacity**: a
ceiling on how much of their credit the community's seed will cover, non-transferable,
not for sale, held in the stakes others have placed on them, and falling when those
lapse.

## Capacity is a minimum cut

A member's capacity is the maximum flow into their account from the community's
seed members, across directed stakes recording who has paid whose debts down. Gross
capacity is what the community stands behind altogether; residual capacity — what a
purchase consults and a wallet shows — is the same maximum over what outstanding credit
has not already reserved. Seed members *inside* the set being measured supply it
nothing, so a coalition cannot seed itself.

One equation settles four questions: an account with no stakes has capacity zero, so
creating one grants nothing; the stakes are the reputation; the capacity of any set is
bounded by the stakes crossing into it, so identities are free and worthless together;
and volume internal to a set never crosses that set's own boundary, so fabricated trade
is arithmetically void. An adversary who acquires genuine backing worth B obtains at
most B of capacity across every account they control.

## Seed members, and the seed

A seed member is a member who has declared a **seed**: an accepted liability, not a
rank — if those the stakes reach through them fail, that much of the loss is theirs.
Every unit of seed arrives through a ceremony: genesis, or a seed amendment the
community endorsed. A seed may be lowered at any time but never below the flow already
committed through it, and it may not be declared against capacity the community itself
conferred — that inflates the declared total while the community can carry no more. A
seed covers nothing new while its seed member owes, so a loss a seed member leaves
unpaid consumes it: over any number of defaults, what one seed member can lose the
community is its seed once. Zero is absorbing: a community that declared no seed at
genesis can enact nothing and cover nothing.

## What a purchase does, in order

A purchase pays the seller at once. First **netting**: whatever IOUs the seller owes the
buyer are extinguished, the one due soonest first. Then the buyer's **negative debt**,
the newest part first. Then the community's **cover**, as far as the buyer's capacity
carries, at a term inside the cover horizon: the buyer's debt to the community grows by
exactly what is covered, and the seller is paid the same in new negative debt. Cover costs
nobody anything: the buyer owes the price agreed and the seller is paid it whole. Whatever
is left is an **IOU** the seller holds on the buyer, at the seller's own risk — the one
thing a seller is asked to consent to. A wallet shows the parts before anybody signs.

What anybody receives pays their own debts first, soonest due first — the part owed to
the community, then the IOU part, which goes on to its holder — and only the rest is
negative debt. So **a debt is paid by selling to anybody who pays in negative debt**,
and a creditor never has to buy from its own debtor to be repaid. Selling to someone you
owe by IOU repays that IOU first, and reaches your other debts only with what is left of
the price. **Only negative debt retires a debt**: an IOU is not negative debt, so a
purchase nobody covers pays its seller nothing a debt could be paid with. Every purchase
stays on the record: one paid in full from negative debt leaves a closed row naming who
bought what from whom.

## Stakes

A stake is directed and written only by paying: when a member's negative debt pays
somebody's debts down, the payer's stake on that debtor becomes the greater of what it
was and the smaller of what was paid down and what the payer may confer — their seed if
they are a seed member, otherwise their own capacity. An IOU repaid in kind by its
debtor stakes its holder on the whole of what has been repaid on it. So a stake is a
peak and not a sum: running the same loop a thousand times raises it exactly as much as
running it once. A member who only sells owes nothing, so no receipt of theirs pays
anything down and selling earns no standing. Stakes decay each epoch unless renewed, but
an edge never decays below what a live obligation holds on it.

## Covered and uncovered

A purchase is **covered** as far as the buyer's capacity reaches: it reserves a flow of
that much, and the community's recourse stands behind it. What lies beyond capacity a
seller may still sell on an IOU, and that part is **uncovered**: it reserves nothing, no
recourse applies, and the seller bears it alone. One purchase can be both, and payments
release the community's cover first, so the seller risks exactly the IOU. This is how a
community starts. The simplest way in is a newcomer's first sale: a member buys from it and
pays it as any seller is paid, from its balance and then as far as its own capacity covers
it, so the newcomer holds an IOU only for the rest — the row takes a seat unit of the
member's reach — and the member stands behind the newcomer's first purchase, from anybody,
for one term and up to what it paid, covered on its standing where the newcomer has none of
its own, as an inviter stands behind the one it sells. The other way in is a
newcomer's first purchase, covered by the member that invites it, as far as that member's
standing reaches, and an IOU past it; they are paid, the payment writes a stake, and
capacity is its residue. Nothing is lent that the inviter could not have staked by hand,
and what an invitee leaves unpaid is the inviter's loss.

## Negative debt keeps its value

Every part of a negative debt carries a day stamped when it is created, three terms ahead at
genesis (ninety days at the usual thirty), and keeps it when it changes hands. Nothing is
taken from it day by day. Three things can reach it. When a debtor the seed covered
**defaults**, those who stood behind it owe the community their shares as legs,
each its own debt for two terms, paid by what it sells; a leg that falls due unpaid is lent a
slice each day over the term after its date, by the reserve, then by the seed members'
negative debt, then by the parts of anyone's negative debt past their day, then by
everyone's in proportion to what each holds, and stays that member's own debt, owed back to the holders and
a default on its record until it sells as much — what it sells pays it back first, and so
does what its defaulter pays on the claim it holds, and that goes back to the holders in
proportion to what each lent. So what a hoard risks is its share, by amount, of the legs
left unpaid, until those who owe them sell. Held past its day, negative debt also
**carries** a covered debt that falls due unpaid: the largest such holdings pay the
community for it, in pieces, and the debtor owes each piece to its holder for one term more,
paid by what the debtor is paid or when the holder buys from it; unpaid then, the community
pays the holder back and the piece is a default. And a member who **lists beneficiaries** sees each part run
down to nothing by its day, paying those beneficiaries' debts to the community and staking
them as a share would; what they do not owe stays with the member. Nothing else pays a
debt down: a debtor is paid by what it sells, a town's bills among it, and by the listings
that name it. The
cycle the medium is built for is a producer's: buy the inputs on the community's cover, sell
the harvest, and the harvest pays the debt down. The wallet shows each part, earliest day
first, and, while the member lists beneficiaries, the day it runs down into them by. A member
holding negative debt cannot leave the ledger until it has spent it.

## Support is a share of sales

A member may list **beneficiaries**, each with a share of what the member's sales bring
in, paid after the member's own debts falling due within ten days. A share pays down what
the beneficiary owes and never more: what they do not owe stays with the member, so one
who owes nothing takes nothing until they borrow again, and a project is carried by
buying on its own credit and being paid down. The supporter is the payer, so it stakes
the beneficiary it pays down. The beneficiary signs nothing: being paid cannot hurt them.

## When something fails

A debt past maturity with an amount outstanding is in default, the covered part of a
purchase once any carry of it has run its term; the epoch sweep marks it, so no default
waits on anybody noticing. For the part owed to the **community**,
**substitution**: the seed members whose seed carried it step in, split by exactly what
each arc carried — each pays its share from its own negative debt and owes the community
the rest as a leg, a debt of their own, paid by what they sell, the reserve and then the
holders lending it once its term has run and being paid back by what they sell after — and
they hold the defaulter's debt instead, taking it in kind only above the leg. Where the default is a newcomer's first purchase, the member that invited it, or bought
from it, steps in alone. The leg is itself uncovered, so the loss does not walk a hop further out, and the
seed that carried it stays drawn until the defaulter pays and covers nothing new while the
seed member owes the leg. For an **IOU**, nothing: its holder bears it, though every later receipt of the
debtor still pays it. There is no loss pool, because a pledge funded by a signature is
funded by nothing, and making one sound turns it back into the covered tier.

Parties may attach **arbitration** to a purchase: named arbiters, a quorum, a window
counted from the purchase, an award ceiling. When the window closes, and if at least the
quorum attested, the award is the median of every attestation the window received, paid
once by the seller to the buyer — from the seller's negative debt first, then in new
negative debt as far as the seller's capacity covers it, which the seller owes the
community, and owed as an IOU for the rest — bounded by the ceiling and the original
amount: the buyer's remedy
for non-delivery. A minority of the attestations cannot move a median; a minority of the
panel can, when the rest stay silent, so the panel and the quorum are what both parties
agree to.

The sweep also **nets rings** of defaulted IOUs by the smallest hop, with no signature:
every party is already due, so nobody is paid early. Late payment clears a default and
stakes like any payment. Default is a state, not a verdict.

## What writing costs

Writes are feeless: no gas, no fee token, no revenue to anybody. Spam is priced by
**operation bonds**: past a small free allowance each epoch, a transition encumbers
headroom measured against what the community's external seed reaches you for plus the
negative debt you hold, returned on schedule. Sustained exhaustion forfeits bonds — recorded against the member, paid to
nobody. Paying a debt down from negative debt, repaying an IOU in kind, exiting and
lowering a seed by a step or onto its floor are free, so a member without headroom can still pay what they owe.

A **row is seated by its first bonded trade**, not by registration, and it costs its
sponsor a seat unit of their reach — a dial of its own, apart from the bond — held for the
life of the row; negative debt seats nobody. So a community seats
about one row per twenty units of seed and then nobody until a ceremony, and a shop that
only sells seats its newcomers on the reach of the members who owe it. An empty row that
owes nothing and is named by nothing is retired a year later, and the seat comes back.

## Governance

The electorate is the external seed: an assenting coalition's weight is its share of the
seed that arrived through ceremonies, because that is the one quantity a signature
cannot manufacture. Ordinary members have no vote, which is the decision rather than an
oversight. Eight constants are governed within fixed safe ranges — the client's risk
midpoint, the visibility policy, the bond fraction, the decay ratio, the seed-amendment
rate, the cover horizon, how many terms ahead negative debt is stamped, one to four,
which is how long a listing takes to run it down (a vote on it moves only negative debt
created after it, since each part carries its own day), and the seat fraction — and each
but the risk midpoint and the amendment rate moves one step an enactment, so a vote can
always be voted back. Changing who orders the ledger, the
seed itself or the visibility of amounts takes two thirds of the seed; anything else a
half, and neither bar can be amended. A suspended member may still pay, be paid, lower a seed and vote on their own
reinstatement.

A seed member that owes votes with its whole declaration until a leg the levy lent it stands
unpaid three terms past its date; past that it votes with its declaration less those legs, and
the day it repays it votes whole again. One that has signed nothing for twelve terms — a year
at the genesis term — votes with nothing until its next signature, an assent included. An act
that carries only because seed members fell silent is recorded and not enacted: it waits three
terms, and the boundary enacts it then only if the live roll still carries it, so a silent
member has the whole wait to sign and count again; its author may withdraw it meanwhile.

A **seed amendment** is a proposal whose author adds to their own declared seed; it
takes two thirds of the seed without its author, and amendments in one epoch may add at
most a fixed fraction of the seed the epoch opened with — a rate that compounds, so it
bounds how fast the seed grows and not where it stops. One larger than a whole epoch's share is refused when it is proposed. **Re-denomination** changes the
unit by a bounded factor, scaling every amount — debts, negative debts, stakes,
reservations, seeds, bonds, a panel's bounds — together, so every capacity scales by
that factor and every ratio is preserved; rounding is always down, and a claim that
rounds to nothing loses its seed's cover rather than its debt.

## What it refuses, and what it costs

No rent on the medium, no lasting store of value, no lender of last resort, no
macroprudential brake, and no bridge to another ledger: a separate deployment is a
separate system with no credit path to it. The thesis is conditional — clearing beats
settling in currency only where enough of what a community buys is available from within
it — and a community that fails that test cannot be persuaded into this by any
mechanism. A seed is sized on peak simultaneous covered credit, never annual volume; err
low, because understating it costs friction while overstating it cannot be corrected.
Provision for a month is negative debt; provision to a date is an IOU sold at a long
term, the holder's own risk; provision across seasons is capacity, which decays;
provision across decades belongs to institutions, which are members like any other.

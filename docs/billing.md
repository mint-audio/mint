# Selling memberships

Mint can charge for accounts through Stripe. It is off by default, and while it is off nothing in the browser or the phone app mentions plans.

## Before you start

- **You need the right to offer the music.** Streaming a recording to paying members needs a license from whoever owns it. A policy page doesn't change that. So with a live Stripe key Mint refuses to run billing together with imports, which can bring songs you have no rights to, and sign-up doesn't open while the library has songs from a source that doesn't say you may sell them or that have a non-commercial license (CC BY-NC), such as some that Free music brought before you turned billing on. Their details show the license, and **Admin portal → More → Plans** counts them. With a test key nothing is sold, so you can try all of it with the library you have.
- The legal pages are drafts, not legal advice. Have them checked for the country you and your members live in.
- Mint sends no email. Addresses aren't verified, and people who forget their password have to write to you. Stripe sends the receipts if you turn that on in its dashboard.
- Prices and taxes are yours to get right. Stripe Tax can work out the tax, but registering for it is up to you.
- Apps sold through Google Play or the App Store usually have to use the store's own payments. The app Mint builds is installed from your server.

## Turn it on

1. In the launcher's Settings turn on **Sell memberships**, or set `enabled = true` under `[billing]`. Before you use a live key, turn off imports too (`imports = false` under `[features]`).
2. Run `mint billing login` and paste a secret key from Stripe's dashboard. Start with a test key (`sk_test_…`); no real money moves with it. Mint makes the webhook in Stripe itself, which needs a public HTTPS address.
3. Run `mint restart`, then open **Admin portal → More → Plans**. The list there says what is missing: business details, the legal pages, and at least one open plan.
4. Press **Open**. Everybody who already has an account keeps everything for free.

Try it with a new account and the card `4242 4242 4242 4242`; accounts from before you pressed Open have everything already. Anybody can use that card, so in test mode you still approve new accounts yourself. Then repeat step 2 with your live key. Mint makes your plans and offers again in the live account, forgets the memberships and uses from the test, and closes sign-up until you press **Open** again; whoever joined for the test then has everything, like everybody from before. While members pay through one Stripe account, Mint doesn't move to another one or to a test key: it stops selling and says so under **Admin portal → More → Plans**. `mint billing status` shows what is connected and `mint billing logout` forgets the keys.

## What you can set

- **Plans**: name, price by month and year, free trial, what is included (downloads, mixes, singing, videos, Ask Mint), and the sound: data saver, 128 kbit/s or the original. A plan for 0 is the free one; without it, nothing plays until somebody pays. A new price is for new members only. A closed plan stays with whoever has it.
- **Offers**: a percentage off for everybody, for people who left, for people about to cancel, or for whoever has a code. With a last day, the time left is shown as it really is. The price afterwards is always next to the offer.
- **Members**: who has which plan, and plans given as a gift.
- **Legal**: terms, privacy, refunds, copyright and cookies. Each time you publish, that is a new version. Mint keeps who agreed to which version, when and where, and asks again when you say the change matters.
- **Business**: who people buy from, the currency and the words on the front page.

The overview counts how many people saw the front page, looked at the plans, joined, tried and paid, by day and without who they were.

## How it works

The server decides (`services/api-rs/src/billing/`): `guard` answers 402 with `{"error", "upgrade"}` for something outside a plan, and `allowed` sends a smaller copy of a song when the plan's sound is lower. The apps only show the plan that has it. Cards, invoices, changing and cancelling are on Stripe's pages, so no card number reaches Mint. Stripe's messages are checked by signature, and the state is always read back from Stripe, so a lost or repeated message does no harm. After a failed payment a member keeps the plan for 7 days. Deleting an account ends its subscription.

The pages are `plans.tsx`, `billing.tsx`, `plans-admin.tsx` and `public-home.tsx` in `apps/web/src/browser/`, and `features/plan/` in the phone app; prices and words come from `packages/client/src/billing.ts`.

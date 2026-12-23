import { useEffect, useState } from "react";
import { appInviteLink, readInvite } from "@mint/client/joining";
import type { BrowserUser } from "./auth-api";
import Link from "./link";
import { navigate } from "./navigation";
import { usePublicHome } from "./public-home";
import { RequestForm } from "./request-form";
import { JoinWithStem } from "./stem";
import { useSearchParams } from "./navigation";
import { offerFor, priceOf } from "@mint/client/billing";

export default function RequestAccessPage({ user }: { user: BrowserUser | null }) {
  const [invite, setInvite] = useState(() => readInvite(window.location.href)?.invite);
  // Pasting a newer invite over an old one changes only the `#` part, which does not reload the page.
  useEffect(() => {
    const read = () => setInvite(readInvite(window.location.href)?.invite);
    window.addEventListener("hashchange", read);
    return () => window.removeEventListener("hashchange", read);
  }, []);
  const home = usePublicHome(), query = useSearchParams(), selling = !invite && !!home?.selling;
  const plan = selling ? home.plans.find(({ id }) => id === query.get("pick")) : undefined, every = query.get("every") === "month" ? "month" as const : "year" as const;
  const dropInvite = () => { navigate("/request-access", true); setInvite(undefined); };
  if (invite && user) return <div className="mx-auto max-w-xl px-5 py-20">
    <h1 className="text-4xl font-bold tracking-tight">You&rsquo;re already in.</h1>
    <p className="mt-4 text-muted">You&rsquo;re signed in as {user.name}. This invite still works, so send the link to the person it&rsquo;s for.</p>
    <Link href="/app" className="mt-8 inline-flex min-h-11 items-center rounded-full bg-mint px-5 text-sm font-bold text-mint-ink hover:bg-mint-strong">Open Mint</Link>
  </div>;
  return (
    <div className="mx-auto grid max-w-5xl gap-12 px-5 py-16 sm:px-8 md:grid-cols-[1fr_24rem] md:py-20">
      <div>
        <h1 className="text-4xl font-bold tracking-tight sm:text-5xl">{invite ? "You\u2019re invited to Mint." : "Your music starts here."}</h1>
        <p className="mt-4 max-w-prose text-lg text-muted">
          {invite ? "Pick a name and password and start listening right away."
            : selling ? plan ? `${plan.name}: ${priceOf(plan, every, home.currency, { trial: true, offer: offerFor(plan, home.offers) }).then || "free for as long as you like"}. First your account, then the rest.` : "Make your account and start listening. You can choose a plan later."
            : "Request a place in this private listening room. Choose your sign-in details now; your account opens after an administrator approves it."}
        </p>
        {invite ? /Android|iPhone|iPad/.test(navigator.userAgent) && <a href={appInviteLink(window.location.origin, invite)}
          className="mt-8 inline-flex min-h-11 items-center rounded-full bg-elevated px-5 text-sm font-semibold hover:bg-hover">I have the Mint app</a>
        : selling ? <Link href="/plans" className="mt-8 inline-flex min-h-11 items-center rounded-full bg-elevated px-5 text-sm font-semibold hover:bg-hover">{plan ? "Choose another plan" : "See the plans"}</Link>
        : <ol className="mt-8 flex max-w-prose list-decimal flex-col gap-3 pl-5 text-sm leading-relaxed text-muted">
          <li>Submit your name, email and password below.</li>
          <li>Your administrator reviews the request. Approval timing depends on the server.</li>
          <li>Once approved, sign in, find a song, and press play. No other music-service account is needed.</li>
        </ol>}
        <p className="mt-8 text-sm text-muted">
          {invite || selling ? "Already have an account?" : "Already approved?"}{" "}
          <Link href="/login" className="inline-flex min-h-11 items-center font-semibold text-fg underline-offset-4 hover:underline">
            Sign in
          </Link>
        </p>
      </div>
      <div>
        <JoinWithStem key={invite} />
        <RequestForm key={`form ${invite}`} invite={invite} onDropInvite={dropInvite} legal={home?.legal ?? []} selling={selling} pick={plan?.id} every={every} />
      </div>
    </div>
  );
}

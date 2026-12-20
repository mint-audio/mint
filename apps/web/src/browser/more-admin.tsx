import { ChevronRight, Cpu, CreditCard, Ellipsis, Flag, Gift, LifeBuoy, Radio, Waves } from "lucide-react";
import type { BrowserUser } from "./auth-api";
import Link from "./link";
import { AdminHeader, panel } from "./stations-admin/shared";

/** What not every server uses. */
const sections = [
  { tab: "stations", label: "Stations", about: "Ready-made playlists for everybody here", icon: Radio },
  { tab: "reports", label: "Reports", about: "What members say is wrong with a song", icon: Flag },
  { tab: "help", label: "Help", about: "The articles that members read, and what they looked for", icon: LifeBuoy },
  { tab: "plans", label: "Plans", about: "Sell memberships", icon: CreditCard },
  { tab: "workers", label: "Workers", about: "Friends’ computers that help this server", icon: Cpu },
  { tab: "analysis", label: "Analysis", about: "How Mint measures tempo, key and loudness", icon: Waves },
  { tab: "wrapped", label: "Wrapped", about: "Everybody’s year in music", icon: Gift },
] as const;

export function BrowserMoreAdmin({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <p role="status" className="text-muted">An administrator account is required for this page.</p>;
  return <section className="mx-auto max-w-5xl space-y-6 pb-10">
    <AdminHeader icon={Ellipsis} title="More" description="Parts of Mint that not every server needs." />
    <ul className={`${panel} divide-y divide-line/50 !py-2`}>{sections.map(({ tab, label, about, icon: Icon }) => <li key={tab}>
      <Link href={`/app/manage?tab=${tab}`} className="-mx-2 flex min-h-16 items-center gap-4 rounded-xl px-2 py-3 hover:bg-hover">
        <Icon className="size-5 shrink-0 text-muted" aria-hidden /><span className="min-w-0 flex-1"><span className="block font-semibold">{label}</span><span className="block text-sm text-muted">{about}</span></span><ChevronRight className="size-4 shrink-0 text-muted" aria-hidden /></Link></li>)}</ul>
  </section>;
}

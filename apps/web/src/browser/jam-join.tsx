import { useEffect, useState } from "react";
import { Users } from "lucide-react";
import { Button, Skeleton } from "@/components/ui/primitives";
import { useJam } from "./jam-context";
import { JamError, previewJam } from "./jam-api";
import { JamAvatar } from "./jam-panel";
import { displayCode, nextHost, normalizeCode, peopleLine, type JamPreview } from "./jam-state";
import Link from "./link";
import { navigate } from "./navigation";

/** The invite landing page: /app/jam/<code>. */
export function BrowserJamJoin({ code: raw }: { code: string }) {
  const jam = useJam();
  const code = normalizeCode(raw);
  // "ended" also covers a replaced code. When the look itself failed, joining may still work.
  const [preview, setPreview] = useState<JamPreview | "checking" | "ended" | "unknown">("checking");
  const [error, setError] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    void previewJam(code, controller.signal).catch((failure: unknown) => failure instanceof JamError && failure.status === 404 ? "ended" as const : "unknown" as const)
      .then((value) => { if (!controller.signal.aborted) setPreview(value); });
    return () => controller.abort();
  }, [code]);
  if (!jam) return null;
  const inThis = jam.jam && normalizeCode(jam.jam.code) === code;
  const inOther = jam.jam && !inThis;
  const join = async (listen: boolean) => {
    setError("");
    if (inOther) await jam.leave();
    if (await jam.join(code, listen)) { navigate("/app", true); jam.openPanel(); }
    else setError("That Jam couldn’t be joined. The code may have changed or the Jam has ended.");
  };
  const view = typeof preview === "object" ? preview : null;
  const host = view?.members.find((member) => member.userId === view.hostId);
  if (preview === "ended" && !inThis) return <div className="mx-auto flex max-w-md flex-col items-center px-2 py-10 text-center sm:py-16">
    <div aria-hidden className="grid size-20 place-items-center rounded-full bg-surface text-muted"><Users className="size-9" /></div>
    <h1 className="mt-6 text-3xl font-bold tracking-tight">This Jam has ended</h1>
    <p className="mt-2 text-muted">Or its code was changed. Ask for a new invite.</p>
    <Link href="/app" className="mt-8 inline-flex min-h-11 items-center text-sm text-muted hover:text-fg">Go home</Link>
  </div>;
  return <div className="mx-auto flex max-w-md flex-col items-center px-2 py-10 text-center sm:py-16">
    <h1 className="sr-only">Join a Jam</h1>
    <div aria-hidden className="grid size-20 place-items-center rounded-full bg-mint/15 text-mint"><Users className="size-9" /></div>
    <p className="mt-6 text-sm font-semibold uppercase tracking-wide text-mint">You’re invited to a Jam</p>
    {preview === "checking" ? <div role="status" className="mt-3 flex flex-col items-center gap-3"><span className="sr-only">Looking up the Jam…</span>
      <Skeleton className="h-9 w-56" /><Skeleton className="h-5 w-36" /><Skeleton className="mt-2 size-10 rounded-full" /></div>
      : <p className="mt-2 text-3xl font-bold tracking-tight">{view?.name || "Listen together"}</p>}
    {host && <p className="mt-2 text-muted">Hosted by {host.name}</p>}
    {view && <div className="mt-5 flex flex-col items-center gap-2">
      <div className="flex -space-x-2">{view.members.slice(0, 6).map((member) => <JamAvatar key={member.userId} name={member.name} userId={member.userId} host={member === host} />)}</div>
      <p className="text-sm text-muted">{peopleLine(view.members)} listening</p>
    </div>}
    <p className="mt-6 font-mono text-xl tracking-[0.2em] text-muted" aria-label={`Code ${code.split("").join(" ")}`}>{displayCode(code)}</p>
    {inThis ? <>
      <p role="status" className="mt-8 text-muted">You’re already in this Jam.</p>
      <Button className="mt-4" onClick={() => { navigate("/app", true); jam.openPanel(); }}>Open Jam</Button>
    </> : <>
      {inOther && <p role="status" className="mt-8 text-muted">{jam.jam!.isHost && !nextHost(jam.jam!) ? "Joining ends the Jam you’re hosting." : "Joining leaves the Jam you’re in."}</p>}
      <div className={`${inOther ? "mt-4" : "mt-8"} flex w-full max-w-60 flex-col gap-3`}>
        <Button size="lg" loading={jam.busy || jam.checking} onClick={() => void join(true)}>Listen here too</Button>
        {view?.guestsCanAdd !== false && <Button size="lg" variant="secondary" disabled={jam.busy || jam.checking} onClick={() => void join(false)}>Just add songs</Button>}
      </div>
      <p className="mt-4 max-w-xs text-sm text-muted">{view?.guestsCanAdd === false ? "The Jam replaces what’s in your player. You can leave any time."
        : "In the same room? Add songs while another device plays them. You can switch any time."}</p>
    </>}
    {error && <p role="alert" className="mt-4 text-sm text-danger">{error}</p>}
    <Link href="/app" className="mt-8 inline-flex min-h-11 items-center text-sm text-muted hover:text-fg">Not now</Link>
  </div>;
}

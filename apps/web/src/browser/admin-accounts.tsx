"use client";

import * as React from "react";
import clsx from "clsx";
import { Bell, Check, Inbox, KeyRound, Loader2, Music, Search, ShieldCheck, ShieldOff, Trash2, UserCheck, UserPlus, UserX, Users } from "lucide-react";
import { useToast } from "@/components/ui/toast";
import { timeAgo } from "@/lib/format";
import { ConfirmDialog } from "../components/ui/confirm-dialog";
import { Dialog } from "../components/ui/interactive";
import { CopyField } from "./agent-access";
import type { BrowserUser } from "./auth-api";
import { cancelInvites, createInvite, resetAdminAccountPassword, type AccountChange, type AccountFilter, type AdminAccount } from "./admin-accounts-api";
import { AdminAccountsState, type AccountsState } from "./admin-accounts-state";
import { alertsAvailable } from "./join-alerts";
import { useOptionalRealtime } from "@/components/realtime";
import { JamQr } from "./jam-qr";
import { StemJoinRule } from "./stem";
import { inviteLink } from "@mint/client/joining";

import { AdminHeader, Badge, danger, focus, primary, secondary } from "./stations-admin/shared";
const tabs: { value: AccountFilter; label: string; empty: { title: string; body: string } }[] = [
  { value: "pending", label: "Requests", empty: { title: "No requests waiting", body: "When someone asks for access it will show up here for you to approve or decline." } },
  { value: "active", label: "Members", empty: { title: "No members yet", body: "Approved accounts that can sign in to Mint appear here." } },
  { value: "disabled", label: "Suspended", empty: { title: "Nobody is suspended", body: "Suspended accounts are signed out and can’t sign in until you restore them." } },
  { value: "denied", label: "Declined", empty: { title: "Nobody was declined", body: "People you turn down appear here, so you can still let them in." } },
];

type Confirmation = { account: AdminAccount; change: AccountChange; title: string; description: string; label: string; danger: boolean };

export function BrowserAdminAccounts({ user }: { user: BrowserUser }) {
  if (user.role !== "admin") return <section><h1 className="text-3xl font-bold">Account administration</h1>
    <p role="alert" className="mt-4 text-warn">An administrator account is required for this page.</p></section>;
  return <AdminAccounts key={user.id} userId={user.id} />;
}

function AdminAccounts({ userId }: { userId: string }) {
  const [state, setState] = React.useState<AccountsState>({
    filter: "pending", users: null, nextCursor: null, pending: null, busy: true, saving: false, error: "", notice: "",
  });
  const [confirmation, setConfirmation] = React.useState<Confirmation | null>(null);
  const [resetting, setResetting] = React.useState<AdminAccount | null>(null);
  const [inviting, setInviting] = React.useState(false);
  const controller = React.useRef<AdminAccountsState | null>(null);
  React.useEffect(() => {
    const current = new AdminAccountsState(setState);
    controller.current = current;
    void current.load();
    return () => { current.dispose(); controller.current = null; };
  }, []);

  const confirm = (account: AdminAccount, change: AccountChange) => {
    if (change.kind === "decision") {
      setConfirmation({
        account, change, title: change.approve ? "Approve account" : "Reject account",
        description: change.approve ? `Allow ${account.name} to sign in?` : `Reject the access request from ${account.name}?`,
        label: change.approve ? "Approve" : "Reject", danger: !change.approve,
      });
    } else if (change.kind === "status") {
      const label = change.status === "disabled" ? "Suspend" : account.status === "denied" ? "Let in" : "Restore";
      setConfirmation({
        account, change, title: label === "Let in" ? `Let ${account.name} in?` : `${label} account`,
        description: change.status === "disabled"
          ? `Suspend ${account.name}? Their existing sessions will be revoked.`
          : label === "Let in" ? "They can sign in the way they asked: with their email and password, or with Stem."
          : `Allow ${account.name} to sign in again?`,
        label, danger: change.status === "disabled",
      });
    } else if (change.kind === "clean") {
      setConfirmation({
        account, change, title: change.only ? "Only clean songs?" : "Allow all songs?",
        description: change.only
          ? `${account.name} gets the clean version of explicit songs, or doesn’t see them. Mint looks up the songs it already has in the background, so some may still show up at first.`
          : `${account.name} can play explicit songs again.`,
        label: change.only ? "Clean songs only" : "Allow all songs", danger: false,
      });
    } else if (change.kind === "delete") {
      setConfirmation({
        account, change, title: `Delete ${account.name}?`,
        description: account.status === "denied" ? "Their request is removed. They can ask again later."
          : "Their likes, playlists and listening history are deleted for good. Playlists they share stay with the people in them.",
        label: "Delete", danger: true,
      });
    } else {
      setConfirmation({
        account, change, title: "Change account role",
        description: change.role === "admin"
          ? `Make ${account.name} an administrator? Administrators can manage accounts.`
          : `Remove administrator access from ${account.name}?`,
        label: change.role === "admin" ? "Make administrator" : "Remove administrator", danger: change.role === "user",
      });
    }
  };

  useOptionalRealtime((event) => {
    const { filter, busy } = controller.current?.state ?? {};
    if (event?.type === "access-request" && event.data?.requested && filter === "pending" && !busy) void controller.current?.load();
  });
  const { showToast } = useToast();
  const [canAlert, setCanAlert] = React.useState(() => alertsAvailable() && Notification.permission === "default");
  const [query, setQuery] = React.useState("");
  React.useEffect(() => { if (state.notice) showToast(state.notice, "success"); }, [state.notice, showToast]);
  const current = tabs.find((tab) => tab.value === state.filter)!;
  const needle = query.trim().toLowerCase();
  const shown = (state.users ?? []).filter((account) => !needle || account.name.toLowerCase().includes(needle) || account.email.toLowerCase().includes(needle));
  const pending = state.pending ?? 0;

  return <section className="mx-auto max-w-4xl pb-16">
    <AdminHeader icon={Users} title="Members" description="Approve access requests, choose who can administer Mint, and suspend accounts that shouldn’t sign in.">
      <button type="button" className={primary} onClick={() => setInviting(true)}><UserPlus className="size-4" aria-hidden />Invite someone</button>
      {canAlert && <button type="button" className={secondary} onClick={() => void Notification.requestPermission().then((answer) => {
        setCanAlert(answer === "default");
        if (answer === "granted") showToast("You’ll get an alert while Mint is open in a tab", "success");
      })}><Bell className="size-4" aria-hidden />Alert me about requests</button>}
      {state.pending !== null && <Badge tone={pending ? "warn" : "action"}>{pending ? `${pending} awaiting approval` : "No requests waiting"}</Badge>}
    </AdminHeader>
    <StemJoinRule />

    <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
      <div role="tablist" aria-label="Account status" className="inline-flex max-w-full overflow-x-auto rounded-full bg-surface p-1 ring-1 ring-line/50 [scrollbar-width:none]">
        {tabs.map(({ value, label }) => <button key={value} role="tab" type="button" aria-selected={state.filter === value}
          disabled={state.busy && state.users !== null} onClick={() => { setQuery(""); void controller.current?.load(value); }}
          className={clsx("min-h-11 shrink-0 whitespace-nowrap rounded-full px-3 text-sm font-semibold transition sm:px-4", focus, state.filter === value ? "bg-elevated text-fg shadow" : "text-muted hover:text-fg")}>
          {label}{value === "pending" && pending ? ` · ${pending}` : ""}</button>)}
      </div>
      {state.users && state.users.length > 0 && <label className="relative block w-full sm:w-64">
        <span className="sr-only">Search accounts</span>
        <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
        <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Search name or email"
          className={clsx("min-h-11 w-full rounded-full bg-surface pl-9 pr-4 text-sm ring-1 ring-line/60 placeholder:text-muted", focus)} />
      </label>}
    </div>

    {state.error && <div role="alert" className="mt-6 text-sm text-danger">
      <p>{state.error}</p>
      {!state.users && <button type="button" className={`${secondary} mt-3`} disabled={state.busy}
        onClick={() => void controller.current?.load()}>Try again</button>}
    </div>}
    {state.busy && !state.users && <div className="mt-6 space-y-3" aria-busy aria-label="Loading accounts">
      {[0, 1, 2].map((key) => <div key={key} className="h-28 animate-pulse rounded-2xl bg-surface/70" />)}</div>}

    {state.users && <>
      {shown.length === 0 && !state.busy ? <div className="mt-6 grid place-items-center rounded-2xl border border-dashed border-line/60 px-6 py-16 text-center">
        <span className="grid size-14 place-items-center rounded-full bg-action/15 text-action">{needle ? <Search className="size-7" aria-hidden /> : <Inbox className="size-7" aria-hidden />}</span>
        <h2 className="mt-4 text-lg font-bold">{needle ? "No matches" : current.empty.title}</h2>
        <p className="mt-1 max-w-sm text-sm text-muted">{needle ? `Nobody here matches “${query.trim()}”.` : current.empty.body}</p>
      </div> : <ul className="mt-6 space-y-3">
        {shown.map((account) => <AccountCard key={account.id} account={account} self={account.id === userId} busy={state.busy} onChange={(change) => confirm(account, change)} onResetPassword={() => setResetting(account)} />)}
      </ul>}
      {state.busy && <p role="status" className="mt-4 flex items-center justify-center gap-2 text-sm text-muted"><Loader2 className="size-4 animate-spin" aria-hidden />{state.saving ? "Updating account…" : "Loading…"}</p>}
      {state.nextCursor && <div className="mt-5 text-center"><button type="button" className={secondary} disabled={state.busy}
        onClick={() => void controller.current?.load(state.filter, true)}>Load more</button></div>}
    </>}
    <ConfirmDialog open={confirmation !== null} onOpenChange={(open) => { if (!open) setConfirmation(null); }}
      title={confirmation?.title ?? "Confirm action"} description={confirmation?.description}
      confirmLabel={confirmation?.label} tone={confirmation?.danger ? "danger" : "primary"}
      onConfirm={() => {
        if (!confirmation) return;
        const { account, change } = confirmation;
        setConfirmation(null);
        void controller.current?.change(account.id, change);
      }} />
    {inviting && <InviteDialog onClose={() => setInviting(false)} />}
    {resetting && <ResetPassword account={resetting} onClose={() => setResetting(null)} />}
  </section>;
}

function InviteDialog({ onClose }: { onClose: () => void }) {
  const { showToast } = useToast();
  const [link, setLink] = React.useState("");
  const [busy, setBusy] = React.useState(true);
  const [error, setError] = React.useState("");
  const create = React.useCallback(async () => {
    setBusy(true); setError("");
    try { setLink(inviteLink(window.location.origin, await createInvite())); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "The invite could not be made. Try again."); }
    finally { setBusy(false); }
  }, []);
  const asked = React.useRef(false);
  React.useEffect(() => { if (!asked.current) { asked.current = true; void create(); } }, [create]);
  const cancel = async () => {
    setBusy(true); setError("");
    try { await cancelInvites(); showToast("Unused invites cancelled", "success"); onClose(); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "The invites could not be cancelled. Try again."); setBusy(false); }
  };
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title="Invite someone">
    {link ? <>
      <JamQr text={link} label="QR code that opens the invite" className="mx-auto mb-5 size-52 rounded-xl" />
      <CopyField label="Invite link" value={link} />
      <p className="mt-4 text-sm leading-relaxed text-muted">Send it to one person. They pick a name and password and can listen right away. It works once, for 7 days.</p>
      {/^(localhost|127\.)/.test(window.location.hostname) && <p className="mt-3 text-sm text-warn">This link only works on this computer. Open Mint at the address your friends use to invite them.</p>}
    </> : busy && <div className="mx-auto mb-5 size-52 animate-pulse rounded-xl bg-elevated" role="status" aria-label="Making an invite" />}
    {error && <p role="alert" className="mt-4 text-sm text-danger">{error}</p>}
    <div className="mt-6 flex flex-wrap justify-end gap-2">
      {link && <button type="button" className={danger} disabled={busy} onClick={() => void cancel()}>Cancel unused invites</button>}
      {link ? <button type="button" className={primary} onClick={onClose}>Done</button>
        : <button type="button" className={primary} disabled={busy} onClick={() => void create()}>Try again</button>}
    </div>
  </Dialog>;
}

/** The new password lives only in this dialog; closing it is the last time anyone sees it. */
function ResetPassword({ account, onClose }: { account: AdminAccount; onClose: () => void }) {
  const [password, setPassword] = React.useState("");
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState("");
  const dismissed = React.useRef(false);
  const reset = async () => {
    setBusy(true); setError("");
    try { setPassword(await resetAdminAccountPassword(account.id)); }
    catch (failure) {
      if (dismissed.current) return onClose();
      setError(failure instanceof Error ? failure.message : "The password could not be reset. Try again.");
    }
    finally { setBusy(false); }
  };
  // Closed mid-reset, the old password may already be gone, so the new one must still be shown.
  const close = () => { if (busy) dismissed.current = true; else onClose(); };
  if (password) return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title={`New password for ${account.name}`}>
    <CopyField label="Password" value={password} />
    <p className="mt-4 text-sm leading-relaxed text-muted">Send this privately. It’s shown only once, and they can change it in Settings.</p>
    <div className="mt-6 flex justify-end"><button type="button" className={primary} onClick={onClose}>Done</button></div>
  </Dialog>;
  return <ConfirmDialog open onClose={close} busy={busy} title="Reset password" confirmLabel="Reset password"
    description={<>
      <p>{`Give ${account.name} a new password? Their old one stops working and they’re signed out everywhere.`}</p>
      {error && <p role="alert" className="mt-3 text-danger">{error}</p>}
    </>} onConfirm={reset} />;
}

function AccountCard({ account, self, busy, onChange, onResetPassword }: {
  account: AdminAccount; self: boolean; busy: boolean; onChange: (change: AccountChange) => void; onResetPassword: () => void;
}) {
  const admin = account.role === "admin";
  const offer = account.status === "active" ? "Suspend" : account.status === "denied" ? "Let in" : "Restore";
  return <li className="rounded-2xl border border-line/50 bg-surface/60 p-4 transition sm:p-5">
    <div className="flex items-start gap-3 sm:gap-4">
      <span aria-hidden className="grid size-12 shrink-0 place-items-center rounded-full bg-action/15 text-base font-extrabold text-action ring-1 ring-action/25">{(account.name[0] ?? "?").toUpperCase()}</span>
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <h2 className="break-words text-[15px] font-bold">{account.name}</h2>
          {self && <span className="rounded-full bg-elevated px-2 py-0.5 text-[11px] font-semibold text-muted">You</span>}
          {admin && <span className="inline-flex items-center gap-1 rounded-full bg-action/15 px-2 py-0.5 text-[11px] font-semibold text-action"><ShieldCheck className="size-3" aria-hidden />Admin</span>}
          {account.status === "disabled" && <span className="rounded-full bg-danger/15 px-2 py-0.5 text-[11px] font-semibold text-danger">Suspended</span>}
          {account.cleanOnly && <span className="rounded-full bg-action/15 px-2 py-0.5 text-[11px] font-semibold text-action">Clean songs only</span>}
        </div>
        <p className="break-all text-sm text-muted">{account.email}</p>
        <p className="mt-0.5 text-xs text-faint">
          {account.status === "pending" || account.status === "denied" ? "Requested" : "Joined"} <time dateTime={account.createdAt} title={new Date(account.createdAt).toLocaleString()}>{timeAgo(account.createdAt)}</time>
        </p>
        {account.requestNote && <blockquote className="mt-3 whitespace-pre-wrap break-words rounded-xl bg-bg/60 px-3 py-2 text-sm ring-1 ring-line/50">
          <span className="mb-0.5 block text-[11px] font-bold uppercase tracking-wider text-muted">Their note</span>{account.requestNote}</blockquote>}
        <div className="mt-4 flex flex-wrap gap-2">
          {account.status === "pending" && <>
            <button type="button" className={primary} disabled={busy} aria-label={`Approve ${account.name}`}
              onClick={() => onChange({ kind: "decision", approve: true })}><Check className="size-4" aria-hidden />Approve</button>
            <button type="button" className={danger} disabled={busy} aria-label={`Reject ${account.name}`}
              onClick={() => onChange({ kind: "decision", approve: false })}><UserX className="size-4" aria-hidden />Decline</button>
          </>}
          {!self && account.status !== "pending" && <>
            {account.status !== "denied" && <button type="button" className={secondary} disabled={busy}
              aria-label={`${admin ? "Remove administrator" : "Make administrator"}: ${account.name}`}
              onClick={() => onChange({ kind: "role", role: admin ? "user" : "admin" })}>
              {admin ? <ShieldOff className="size-4" aria-hidden /> : <ShieldCheck className="size-4" aria-hidden />}{admin ? "Remove admin" : "Make admin"}</button>}
            {account.status === "active" && account.cleanOnly !== undefined && <button type="button" className={secondary} disabled={busy}
              aria-label={`${account.cleanOnly ? "Allow all songs" : "Clean songs only"}: ${account.name}`}
              onClick={() => onChange({ kind: "clean", only: !account.cleanOnly })}>
              <Music className="size-4" aria-hidden />{account.cleanOnly ? "Allow all songs" : "Clean songs only"}</button>}
            {account.status === "active" && <button type="button" className={secondary} disabled={busy}
              aria-label={`Reset password for ${account.name}`} onClick={onResetPassword}><KeyRound className="size-4" aria-hidden />Reset password</button>}
            <button type="button" className={account.status === "active" ? danger : primary} disabled={busy}
              aria-label={`${offer} ${account.name}`}
              onClick={() => onChange({ kind: "status", status: account.status === "active" ? "disabled" : "active" })}>
              {account.status === "active" ? <UserX className="size-4" aria-hidden /> : <UserCheck className="size-4" aria-hidden />}{offer}</button>
            {account.status !== "active" && <button type="button" className={danger} disabled={busy} aria-label={`Delete ${account.name}`}
              onClick={() => onChange({ kind: "delete" })}><Trash2 className="size-4" aria-hidden />Delete</button>}
          </>}
          {self && <p className="text-xs text-muted">This is your account, so it can’t be suspended or demoted here.</p>}
        </div>
      </div>
    </div>
  </li>;
}

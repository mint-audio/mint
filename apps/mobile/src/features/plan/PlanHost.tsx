// What a plan needs on top of the pages: the terms to agree to, and the sheet for something that isn't included.
import React, { useCallback, useEffect, useRef, useState } from "react";
import { AppState, Linking, Pressable, ScrollView, View } from "react-native";
import { LinearGradient } from "expo-linear-gradient";
import { offerFor, perksOf, planWith, type Billing, type Every, type Missing, type Offer, type Plan } from "@mint/client/billing";
import type { Client, ScreenProps } from "../../types";
import { HttpError, upgrades } from "../../services/transport";
import { Check, ChevronRight, X } from "../../ui/icons";
import { Button } from "../../ui/primitives";
import { Sheet, useSheet } from "../../ui/sheets";
import { Text } from "../../ui/text";
import { colors, styles as themed, tint } from "../../ui/theme";
import { GREEN, PlanCards } from "./PlanCards";
import { leave, load, put, settle, usePlan } from "./state";

const says = (error: unknown) => error instanceof Error ? error.message : "Couldn’t reach Mint. Try again.";

/** Opens Stripe's page. Terms that still have to be agreed to show by themselves first. */
export function useCheckout(client: Client) {
  const [busy, setBusy] = useState(""), [error, setError] = useState("");
  const run = async (key: string, path: "checkout" | "portal", body: object) => {
    setBusy(key); setError("");
    try { await leave(client, path, body); return true; }
    catch (failure) { if (failure instanceof HttpError && failure.status === 409) await load(client); setError(says(failure)); return false; }
    finally { setBusy(""); }
  };
  return { busy, error, pick: (plan: Plan, every: Every, offer?: Offer) => run(plan.id, "checkout", { plan: plan.id, every, code: offer?.code }), portal: (cancel = false) => run(cancel ? "cancel" : "portal", "portal", { cancel }) };
}

export function PlanHost({ client, offline, signOut }: { client: Client; offline: boolean; signOut(): void }) {
  const { billing, missing } = usePlan(), sheet = useSheet(), latest = useRef(billing);
  latest.current = billing;
  useEffect(() => { if (!offline) void load(client); }, [client, offline]);
  useEffect(() => () => put({ billing: null, missing: [] }), [client]);
  useEffect(() => {
    const back = AppState.addEventListener("change", next => { if (next === "active") void settle(client).catch(() => {}); });
    return () => back.remove();
  }, [client]);
  const show = useCallback((perk: string) => {
    if (!latest.current) return;
    void client.request("/api/billing/step", "POST", { step: "upgrade" }).catch(() => {});
    sheet(close => <Upgrade client={client} billing={latest.current!} perk={perk} close={close} />);
  }, [client, sheet]);
  useEffect(() => { upgrades.heard = show; return () => { if (upgrades.heard === show) delete upgrades.heard; }; }, [show]);
  return missing.length && !offline ? <Terms client={client} missing={missing} signOut={signOut} /> : null;
}

function Upgrade({ client, billing, perk, close }: { client: Client; billing: Billing; perk: string; close(): void }) {
  const { busy, error, pick, portal } = useCheckout(client), plan = planWith(billing.plans, perk), about = perksOf(billing).find(({ id }) => id === perk);
  return <Sheet close={close} title={about?.name ?? (perk === "listen" ? "Choose a plan to start listening" : "More from Mint")}><View style={{ padding: 18, paddingTop: 4, gap: 16 }}>
    {!!about && <Text style={h.note}>{about.pitch}</Text>}
    {plan && !billing.paying ? <PlanCards billing={billing} plans={[{ ...plan, highlighted: true }]} busy={busy} pick={(...chosen) => void pick(...chosen).then(done => { if (done) close(); })} />
      : <><Text style={h.note}>This isn’t part of your plan.</Text>{billing.paying && <Button primary label="Change your plan" disabled={!!busy} onPress={() => void portal().then(done => { if (done) close(); })} />}</>}
    {!!error && <Text accessibilityRole="alert" style={h.error}>{error}</Text>}
    <Button label="Not now" onPress={close} /></View></Sheet>;
}

/** The box to agree with, never ticked already, and the pages it is about. */
export function Agree({ server, pages, checked, change }: { server: string; pages: { kind: string; title: string }[]; checked: boolean; change(checked: boolean): void }) {
  return <View style={{ gap: 4 }}>
    <Pressable accessibilityRole="checkbox" accessibilityState={{ checked }} onPress={() => change(!checked)} style={h.agree}><View style={[h.box, checked && { backgroundColor: colors.mint, borderColor: colors.mint }]}>{checked && <Check size={16} color={colors.ink} strokeWidth={3} />}</View><Text style={h.agreeText}>I have read and agree to these</Text></Pressable>
    {pages.map(({ kind, title }) => <Pressable key={kind} accessibilityRole="link" onPress={() => void Linking.openURL(`${server}/legal/${kind}`).catch(() => {})} style={h.page}><Text style={h.pageText}>{title}</Text><ChevronRight size={18} color={colors.muted} /></Pressable>)}</View>;
}

function Terms({ client, missing, signOut }: { client: Client; missing: Missing[]; signOut(): void }) {
  const [agreed, setAgreed] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState(""), changed = missing.some(page => page.changed);
  const accept = async () => {
    setBusy(true); setError("");
    try { put({ missing: (await client.request<{ missing: Missing[] }>("/api/legal/accept", "POST", { documents: missing, place: "app" })).missing }); }
    catch (failure) { setError(says(failure)); setBusy(false); }
  };
  return <View accessibilityViewIsModal style={h.cover}><ScrollView contentContainerStyle={h.terms}><Text accessibilityRole="header" style={h.title}>{changed ? "Our terms have changed" : "Before you go on"}</Text>
    <Text style={h.note}>{changed ? "Read what is new, and agree to it to go on." : "Please read these and agree to them."}</Text>
    <Agree server={client.server} pages={missing} checked={agreed} change={setAgreed} />
    {!!error && <Text accessibilityRole="alert" style={h.error}>{error}</Text>}
    <Button primary label={busy ? "Saving…" : "Agree and go on"} disabled={!agreed || busy} onPress={() => void accept()} /><Button label="Sign out" onPress={signOut} /></ScrollView></View>;
}

const SNOOZE = "planCardUntil";
/** A quiet card on Home, for somebody who could have more. Closing it keeps it away for a month. */
export function PlanCard({ client, go }: Pick<ScreenProps, "client" | "go">) {
  const { billing } = usePlan(), [hidden, setHidden] = useState(() => (client.read<number>(SNOOZE) ?? 0) > Date.now());
  if (!billing) return null;
  const late = billing.membership?.status === "past_due", open = () => go({ kind: "plan" });
  if (late || billing.locked) return <Pressable accessibilityRole="button" onPress={open} style={h.late}><Text style={[h.agreeText, { flex: 1, color: colors.danger }]}>{late ? "Your last payment didn’t go through. Update your card to keep your plan." : "Choose a plan to start listening."}</Text><ChevronRight size={20} color={colors.danger} /></Pressable>;
  const plan = billing.plans.find(({ highlighted }) => highlighted) ?? planWith(billing.plans, "listen");
  if (hidden || !billing.selling || billing.everything || billing.paying || !plan) return null;
  const offer = offerFor(plan, billing.offers);
  return <Pressable accessibilityRole="button" onPress={open} style={{ marginBottom: 20 }}><LinearGradient colors={[GREEN[1], GREEN[0]]} start={{ x: 0, y: 0 }} end={{ x: 1, y: 0.4 }} style={h.card}>
    <Text style={h.cardTitle}>{offer ? offer.title : billing.trial && plan.trialDays ? `${plan.name}, free for ${plan.trialDays} days` : `Get more with ${plan.name}`}</Text><Text style={h.cardText}>{plan.blurb || "Better sound, mixes and music without a connection."}</Text>
    <Pressable accessibilityRole="button" accessibilityLabel="Hide this for a month" hitSlop={10} onPress={() => { client.write(SNOOZE, Date.now() + 30 * 86_400_000); setHidden(true); }} style={h.close}><X size={20} color="#000" /></Pressable></LinearGradient></Pressable>;
}

const h = themed(() => ({
  note: { color: colors.muted, fontSize: 15, lineHeight: 21 }, error: { color: colors.danger, fontSize: 15 }, title: { color: colors.text, fontSize: 30, fontWeight: "800", letterSpacing: -0.8 },
  agree: { flexDirection: "row", alignItems: "center", gap: 12, minHeight: 50 }, agreeText: { color: colors.text, fontSize: 15, fontWeight: "600", flexShrink: 1 },
  box: { width: 24, height: 24, borderRadius: 7, borderWidth: 2, borderColor: colors.muted, alignItems: "center", justifyContent: "center" },
  page: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", minHeight: 48, borderRadius: 14, paddingHorizontal: 14, backgroundColor: tint(0.07), marginTop: 4 }, pageText: { color: colors.text, fontSize: 15, fontWeight: "600" },
  cover: { position: "absolute", top: 0, right: 0, bottom: 0, left: 0, zIndex: 50, elevation: 50, backgroundColor: colors.bg }, terms: { flexGrow: 1, justifyContent: "center", padding: 24, gap: 16 },
  late: { flexDirection: "row", alignItems: "center", gap: 10, borderRadius: 20, padding: 16, marginBottom: 20, backgroundColor: tint(0.08) },
  card: { borderRadius: 24, padding: 18, paddingRight: 54 }, cardTitle: { color: "#000", fontSize: 20, fontWeight: "800", letterSpacing: -0.4 }, cardText: { color: "#000000c0", fontSize: 14, fontWeight: "500", marginTop: 3, lineHeight: 19 },
  close: { position: "absolute", top: 10, right: 10, width: 40, height: 40, alignItems: "center", justifyContent: "center" },
}));

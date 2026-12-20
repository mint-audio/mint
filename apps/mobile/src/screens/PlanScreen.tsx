// Settings → Your plan: what somebody has, how to change it, and how to leave it.
import React, { useEffect } from "react";
import { ActivityIndicator, Linking, View } from "react-native";
import { free, membershipLine, perksOf, qualityName } from "@mint/client/billing";
import type { ScreenProps } from "../types";
import { PlanCards } from "../features/plan/PlanCards";
import { useCheckout } from "../features/plan/PlanHost";
import { load, usePlan } from "../features/plan/state";
import { Page } from "../features/settings/ui";
import { s } from "../features/settings/styles";
import { Check, X } from "../ui/icons";
import { Button } from "../ui/primitives";
import { Text } from "../ui/text";
import { colors } from "../ui/theme";

export function PlanPage({ client }: ScreenProps) {
  const { billing } = usePlan(), { busy, error, pick, portal } = useCheckout(client);
  useEffect(() => { void load(client); }, [client]);
  if (!billing) return <Page><ActivityIndicator color={colors.mint} /></Page>;
  const { membership, paying } = billing, late = membership?.status === "past_due";
  return <Page>
    <View style={{ gap: 6 }}><Text accessibilityRole="header" style={{ color: colors.text, fontSize: 36, fontWeight: "800", letterSpacing: -1 }}>{membership && membership.status !== "ended" ? membership.name : billing.everything ? "Everything" : billing.locked ? "No plan yet" : billing.plans.find(free)?.name ?? "Free"}</Text>
      {(billing.everything || !!membership) && <Text style={[s.note, late && { color: colors.danger }]}>{membershipLine(billing)}</Text>}</View>
    {billing.test && <Text style={s.note}>Payments are in test mode. Use card 4242 4242 4242 4242; nothing is charged.</Text>}
    {paying && <View style={s.controls}><Button primary={late || membership?.cancelling} disabled={!!busy} label={late ? "Update your card" : membership?.cancelling ? "Keep my plan" : "Card and invoices"} onPress={() => void portal()} />
      {!membership?.cancelling && <Button disabled={!!busy} label="Cancel" onPress={() => void portal(true)} />}</View>}
    {!!error && <Text accessibilityRole="alert" style={s.error}>{error}</Text>}
    {billing.selling && !billing.everything && <><PlanCards billing={billing} plans={billing.plans} busy={busy} pick={(plan, every, offer) => void (free(plan) ? portal(true) : pick(plan, every, offer))} />
      <Text style={[s.note, { textAlign: "center" }]}>You pay on Stripe’s page in your browser. It shows the exact price before you confirm.</Text><Button label="Refunds and cancelling" onPress={() => void Linking.openURL(`${client.server}/legal/refunds`).catch(() => {})} /></>}
    <View style={s.card}><Text style={s.title}>What you have</Text><Text style={s.name}>{qualityName(billing.quality)}</Text>
      {perksOf(billing).map(({ id, name }) => <View key={id} style={s.row}>{billing.perks[id] ? <Check size={18} color={colors.mint} /> : <X size={18} color={colors.muted} />}<Text style={[s.name, { flex: 1 }, !billing.perks[id] && { color: colors.muted }]}>{name}</Text></View>)}</View>
  </Page>;
}

import React, { useEffect, useState } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";
import { LinearGradient } from "expo-linear-gradient";
import { free, offerFor, planPoints, priceOf, sold, timeLeft, yearSaves, type Billing, type Every, type Offer, type Plan } from "@mint/client/billing";
import { Check } from "../../ui/icons";
import { Text } from "../../ui/text";
import { colors, styles as themed, tint } from "../../ui/theme";

export const GREEN = ["#2fd797", "#0b8fb5"] as const, PINK = ["#e0408f", "#8b3df0"] as const;
/** The same cards as on the web, one below the other. */
export function PlanCards({ billing, plans, busy, pick }: { billing: Billing; plans: Plan[]; busy: string; pick(plan: Plan, every: Every, offer?: Offer): void }) {
  const [every, setEvery] = useState<Every>("year"), [now, setNow] = useState(() => Date.now()), { currency, trial, membership, paying, offers } = billing;
  useEffect(() => { const timer = setInterval(() => setNow(Date.now()), 30_000); return () => clearInterval(timer); }, []);
  const have = plans.find(({ id }) => id === billing.plan), saves = Math.max(0, ...plans.map(yearSaves)), both = plans.some(plan => plan.year) && plans.some(plan => plan.month);
  const deal = paying ? undefined : plans.map(plan => offerFor(plan, offers, now)).find(Boolean);
  return <View style={{ gap: 14 }}>
    {deal && <LinearGradient colors={PINK} start={{ x: 0, y: 0 }} end={{ x: 1, y: 0 }} style={p.deal}><Text style={p.dealText}>{deal.title}</Text><Text style={[p.dealText, { opacity: 0.85, fontWeight: "600" }]}>{deal.percent}% off{deal.endsAt ? `, ${timeLeft(deal.endsAt, now)} left` : ""}</Text></LinearGradient>}
    {both && <View accessibilityRole="radiogroup" style={p.toggle}>{(["month", "year"] as const).map(id => <Pressable key={id} accessibilityRole="radio" accessibilityState={{ checked: every === id }} onPress={() => setEvery(id)} style={[p.way, every === id && { backgroundColor: colors.strong }]}>
      <Text style={[p.wayText, { color: every === id ? colors.bg : colors.muted }]}>{id === "month" ? "Monthly" : saves ? `Yearly, save ${saves}%` : "Yearly"}</Text></Pressable>)}</View>}
    {plans.map(plan => {
      const way: Every = sold(plan, every) ? every : every === "year" ? "month" : "year", offer = paying ? undefined : offerFor(plan, offers, now), price = priceOf(plan, way, currency, { offer, trial });
      const mine = plan.id === billing.plan && (!paying || free(plan) || !membership?.every || membership.every === way), strong = plan.highlighted, ink = strong ? "#000" : colors.text, soft = strong ? "#000000b8" : colors.muted;
      const label = mine ? "Your plan" : paying ? plan.id === billing.plan ? `Pay ${way === "year" ? "yearly" : "monthly"}` : (plan.month ?? 0) > (have?.month ?? 0) ? `Move up to ${plan.name}` : `Change to ${plan.name}` : free(plan) ? "Free" : trial && plan.trialDays ? `Try it free for ${plan.trialDays} days` : `Get ${plan.name}`;
      const inside = <>
        <View style={p.top}><Text accessibilityRole="header" style={[p.name, { color: ink }]}>{plan.name}</Text>{!!plan.badge && <Text style={p.badge}>{plan.badge}</Text>}</View>
        {!!plan.blurb && <Text style={[p.small, { color: soft }]}>{plan.blurb}</Text>}
        <View style={p.price}><Text style={[p.big, { color: ink }]}>{price.price}</Text>{!!price.before && <Text accessibilityLabel={`instead of ${price.before}`} style={[p.before, { color: soft }]}>{price.before}</Text>}<Text style={[p.small, { color: soft, fontWeight: "600" }]}>{price.per}</Text></View>
        <Text style={[p.small, { color: soft }]}>{price.then}</Text>
        {(!mine || paying) && !(free(plan) && !paying) && <Pressable accessibilityRole="button" accessibilityState={{ disabled: mine || !!busy }} disabled={mine || !!busy} onPress={() => pick(plan, way, offer)} style={({ pressed }) => [p.go, { backgroundColor: mine ? tint(0.14) : strong ? "#000" : colors.strong }, (pressed || (!!busy && busy !== plan.id)) && { opacity: 0.6 }]}>
          {busy === plan.id ? <ActivityIndicator color={strong ? "#fff" : colors.bg} /> : <Text style={[p.goText, { color: mine ? ink : strong ? "#fff" : colors.bg }]}>{label}</Text>}</Pressable>}
        <View style={{ gap: 9, marginTop: 16 }}>{planPoints(plan, billing).map(point => <View key={point} style={p.point}><Check size={18} color={ink} strokeWidth={2.5} /><Text style={[p.pointText, { color: ink }]}>{point}</Text></View>)}</View>
      </>;
      return strong ? <LinearGradient key={plan.id} colors={GREEN} style={p.card}>{inside}</LinearGradient> : <View key={plan.id} style={[p.card, p.plain]}>{inside}</View>;
    })}
  </View>;
}

const p = themed(() => ({
  deal: { borderRadius: 18, paddingVertical: 12, paddingHorizontal: 16, alignItems: "center", gap: 2 }, dealText: { color: "#fff", fontSize: 15, fontWeight: "800", textAlign: "center" },
  toggle: { flexDirection: "row", alignSelf: "center", backgroundColor: tint(0.08), borderRadius: 26, padding: 4 },
  way: { minHeight: 44, paddingHorizontal: 18, borderRadius: 22, justifyContent: "center" }, wayText: { fontSize: 14, fontWeight: "700" },
  card: { borderRadius: 26, padding: 20 }, plain: { backgroundColor: tint(0.07), borderWidth: 1, borderColor: tint(0.12) },
  top: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 10 }, name: { fontSize: 21, fontWeight: "800" },
  badge: { color: "#fff", backgroundColor: "#000000d9", fontSize: 12, fontWeight: "700", borderRadius: 12, overflow: "hidden", paddingHorizontal: 10, paddingVertical: 4 },
  small: { fontSize: 14, lineHeight: 19 }, price: { flexDirection: "row", alignItems: "baseline", gap: 8, marginTop: 12, marginBottom: 2 }, big: { fontSize: 42, fontWeight: "800", letterSpacing: -1.5 },
  before: { fontSize: 17, fontWeight: "700", textDecorationLine: "line-through" },
  go: { minHeight: 50, borderRadius: 25, alignItems: "center", justifyContent: "center", marginTop: 16, paddingHorizontal: 16 }, goText: { fontSize: 16, fontWeight: "800" },
  point: { flexDirection: "row", gap: 10 }, pointText: { flex: 1, fontSize: 15, lineHeight: 20 },
}));

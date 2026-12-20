import { useEffect, useRef, useState } from "react";
import { awaitApproval, readInvite } from "@mint/client/joining";
import { KeyboardAvoidingView, Linking, Platform, ScrollView, StyleSheet, View } from "react-native";
import { Text, TextInput } from "../ui/text";
import { LinearGradient } from "expo-linear-gradient";
import Ionicons from "@expo/vector-icons/Ionicons";
import { toAgree, type PublicHome } from "@mint/client/billing";
import { Agree } from "../features/plan/PlanHost";
import { Button } from "../ui/primitives";
import { colors as c, styles as themed } from "../ui/theme";
import { origin, send } from "../services/transport";
import { signIn, type SavedEntry } from "../services/client";

// The browser preview serves the app and proxies /api on one loopback origin (scripts/web-preview.mjs);
// any other server would be cross-origin there, so default to the page's own origin.
export const previewServer = Platform.OS === "web" && typeof location !== "undefined" &&
  ["127.0.0.1", "localhost"].includes(location.hostname) ? location.origin : "";

/** The link that started the app counts once, not again after signing out. */
let opened = false;

export default function Welcome({ enter, notice, last }: {
  enter(session: Awaited<ReturnType<typeof signIn>>): void; notice: string; last?: SavedEntry;
}) {
  const [mode, setMode] = useState<"login" | "access" | "waiting">("login");
  const [values, set] = useState({ server: last?.server ?? previewServer, name: "", email: last?.user.email ?? "", password: "", confirm: "", note: "" });
  const [home, setHome] = useState<PublicHome & { at: string }>(), [agreed, setAgreed] = useState(false);
  const [message, show] = useState(notice);
  const [busy, wait] = useState(false);
  const [invite, setInvite] = useState("");
  const access = mode === "access", waiting = mode === "waiting";
  const selling = access && !invite && !!home?.selling, terms = toAgree(home?.legal ?? []);
  // What this server asks of somebody who joins. An older one says nothing about it.
  useEffect(() => {
    if (!access) return;
    let active = true;
    const timer = setTimeout(() => {
      try { const at = origin(values.server); void send<PublicHome>(at, "/api/public/home").then(next => { if (active) setHome({ ...next, at }); }, () => { if (active) setHome(undefined); }); }
      catch { setHome(undefined); }
    }, 400);
    return () => { active = false; clearTimeout(timer); };
  }, [access, values.server]);
  /** An invite link, opened from a browser or pasted as the server, fills in the server and skips approval. */
  function accept(link: string | null) {
    const found = link && readInvite(link);
    if (!found) return false;
    switchTo("access"); setInvite(found.invite);
    set(old => ({ ...old, server: found.server }));
    return true;
  }
  useEffect(() => {
    if (!opened) void Linking.getInitialURL().then(accept).catch(() => {});
    opened = true;
    const links = Linking.addEventListener("url", event => { accept(event.url); });
    return () => links.remove();
  }, []);
  const field = (key: keyof typeof values, label: string) => {
    const secure = key === "password" || key === "confirm";
    return <View style={{ gap: 7 }}>
      <Text style={s.label}>{label}</Text>
      <TextInput style={s.input} value={values[key]} editable={!busy} accessibilityLabel={label}
        placeholder={key === "server" ? "https://music.example.com" : undefined} placeholderTextColor={c.muted}
        autoCorrect={false} autoCapitalize={key === "name" ? "words" : "none"} secureTextEntry={secure}
        keyboardType={key === "email" ? "email-address" : key === "server" ? "url" : "default"}
        autoComplete={secure ? (access ? "new-password" : "current-password") : key === "email" ? "email" : "off"}
        onChangeText={value => { if (key === "server" && accept(value)) return; set(old => ({ ...old, [key]: value })); }}
        onSubmitEditing={key === "password" && !access ? () => submit() : undefined} />
    </View>;
  };
  function switchTo(next: typeof mode) {
    setMode(next); show(""); setAgreed(false); setInvite("");
    set(old => ({ ...old, password: "", confirm: "" }));
  }
  async function submit() {
    if (busy) return;
    wait(true); show("");
    try {
      const server = origin(values.server);
      const { name, email, password, confirm, note } = values;
      if (access) {
        const result = await send<{ joined?: boolean }>(server, "/api/browser-auth/request-access", "POST", { name, email, password, confirm, ...(agreed && { agree: true }),
          ...(invite ? { invite } : { note, website: "" }) });
        if (!invite && !result.joined) { setMode("waiting"); return; }
        const session = await signIn(server, email, password).catch(() => null);
        if (session) enter(session);
        else { switchTo("login"); show("You're in. Sign in to start listening."); }
      } else enter(await signIn(server, email, password));
    } catch (error) {
      show(error instanceof Error ? error.message : "Could not connect to Mint.");
    } finally { wait(false); }
  }
  const watch = useRef<ReturnType<typeof awaitApproval>>(undefined);
  useEffect(() => {
    if (!waiting) return;
    const { server, email, password } = values;
    const current = watch.current = awaitApproval(() => signIn(origin(server), email, password), enter,
      (text, final) => { if (final) switchTo("login"); show(text); });
    return current.stop;
  }, [waiting]);
  async function check() { wait(true); show(""); await watch.current?.check(); wait(false); }
  return <KeyboardAvoidingView style={{ flex: 1 }} behavior={Platform.OS === "ios" ? "padding" : undefined}>
    <ScrollView keyboardShouldPersistTaps="handled" contentContainerStyle={{ flexGrow: 1 }}>
      <LinearGradient colors={["#174036", "#122421", c.bg]} style={s.hero}>
        <View style={s.logo}><Ionicons name="leaf" size={34} color={c.ink} /></View>
        <Text style={s.heading}>{waiting ? "Request sent" : invite ? "You’re invited" : selling ? "Make your account" : access ? "Request access" : "Welcome to Mint"}</Text>
        <Text style={[s.body, { textAlign: "center" }]}>{waiting ? "Leave this open and Mint starts by itself once an admin lets you in. If you close it, sign in later with the same email and password." :
          invite ? "Pick a name and password and start listening." : selling ? "Start listening right away. You can choose a plan later." : access ? "Ask to join this server." : "Your library, wherever you listen."}</Text>
      </LinearGradient>
      <View style={s.form}>
        {!waiting && field("server", "Mint server")}
        {!waiting && <>
          {access && field("name", "Name")}
          {field("email", "Email")}
          {field("password", access ? "Password · 10 characters minimum" : "Password")}
          {access && <>{field("confirm", "Confirm password")}{!invite && !selling && field("note", "Note for the admin (optional)")}{!!terms.length && <Agree server={home!.at} pages={terms} checked={agreed} change={setAgreed} />}</>}
        </>}
        {!!message && <Text accessibilityRole="alert" style={s.body}>{message}</Text>}
        {waiting ? <Button primary disabled={busy} label={busy ? "Checking…" : "Check now"} onPress={check} /> :
        <Button primary disabled={busy} label={busy ? "Connecting…" : invite ? "Join Mint" : selling ? "Make my account" : access ? "Send request" : "Sign in"} onPress={() => submit()} />}
        {mode === "login" && <Text style={[s.body, { textAlign: "center" }]}>Forgot your password? Ask your admin to reset it.</Text>}
        {mode === "login" ? <Button disabled={busy} label="Join this Mint" onPress={() => switchTo("access")} /> : <Button disabled={busy} label="Back to sign in" onPress={() => switchTo("login")} />}
      </View>
    </ScrollView>
  </KeyboardAvoidingView>;
}

export const s = themed(() => ({
  hero: { paddingVertical: 38, paddingHorizontal: 22, alignItems: "center", gap: 10 },
  logo: { width: 64, height: 64, borderRadius: 32, backgroundColor: c.mint, alignItems: "center", justifyContent: "center", marginBottom: 10 },
  heading: { color: c.text, fontSize: 34, fontWeight: "800", letterSpacing: -1.2, textAlign: "center" },
  body: { color: c.muted, fontSize: 16, lineHeight: 22 },
  form: { width: "100%", maxWidth: 490, alignSelf: "center", paddingHorizontal: 24, paddingBottom: 44, gap: 18 },
  label: { color: c.text, fontWeight: "600", fontSize: 15 },
  input: { color: c.text, backgroundColor: c.surface, borderRadius: 14, padding: 15, minHeight: 54, fontSize: 16, borderWidth: 1, borderColor: c.line },
}));

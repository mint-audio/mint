// The other members on the phone: who invited you, what they play when they share it, and asking someone in by name.
import React, { useContext, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { AppState, Pressable, View } from "react-native";
import { Text, TextInput } from "../../ui/text";
import { PEOPLE_EVERY_MS, createPeople, inviteText, type Listening, type MemberInvite, type Person } from "@mint/client/people";
import type { Client, ScreenProps } from "../../types";
import { Button } from "../../ui/primitives";
import { colors } from "../../ui/theme";
import { Avatar, PeopleContext, usePeople } from "./avatar";
import { s } from "./controls";
import { alongFor, leaveAlong } from "../devices/along";
import { control } from "../settings/sync";
import type { NativePlayer } from "../player/engine";
import { remote } from "../player/remote";
import { Art, ArtistLine } from "../../ui/primitives";

const message = (error: unknown) => error instanceof Error ? error.message : "Couldn’t reach Mint. Try again.";

export function PeopleProvider({ client, offline, notify, children }: {
  client: Client; offline: boolean; notify(message: string): void; children: React.ReactNode;
}) {
  const value = useMemo(() => ({ client, store: createPeople((path, method, body) => client.request(path, method, body)) }), [client]);
  useEffect(() => {
    if (offline) return;
    let active = true;
    const load = () => {
      if (AppState.currentState !== "active") return;
      void value.store.load().then(fresh => {
        if (active && fresh[0]) notify(`${fresh[0].from.name} ${inviteText(fresh[0])}. Join from Home.`);
      });
    };
    load();
    const timer = setInterval(load, PEOPLE_EVERY_MS);
    const opened = AppState.addEventListener("change", load);
    return () => { active = false; clearInterval(timer); opened.remove(); };
  }, [value, offline, notify]);
  return <PeopleContext.Provider value={value}>{children}</PeopleContext.Provider>;
}

/** Looks again when a page is pulled down. */
export const useLoadPeople = () => useContext(PeopleContext)?.store.load;

/** Invites waiting for an answer, on Home. */
export function Invites({ screen }: { screen: ScreenProps }) {
  const store = useContext(PeopleContext)?.store, people = usePeople();
  const [busy, setBusy] = useState(false);
  if (!store || !people?.invites.length || screen.offline) return null;
  async function answer(invite: MemberInvite, accept: boolean) {
    const { kind, id, title, code } = invite;
    // A Jam or Blend shows what it is before joining.
    if (accept && kind !== "playlist") return screen.go({ kind: "social", id: kind === "jam" ? "jam" : "blendInvite", code: code!, title: "Jams & Blends" });
    setBusy(true);
    try {
      await store!.answer(invite, accept);
      if (accept) screen.go({ kind: "playlist", id, title });
    } catch (error) { screen.notify(message(error)); }
    finally { setBusy(false); }
  }
  return <View style={{ gap: 10, marginBottom: 18 }}>
    {people.invites.map(invite => <View key={invite.id} style={{ gap: 12, padding: 14, borderRadius: 20, backgroundColor: "rgba(63,224,160,0.12)" }}>
      <View style={[s.row, { gap: 12 }]}>
        <Avatar person={invite.from} />
        <Text style={{ flex: 1, color: colors.text, fontSize: 15, lineHeight: 21 }}><Text style={{ fontWeight: "800" }}>{invite.from.name}</Text> {inviteText(invite)}</Text>
      </View>
      <View style={s.row}>
        <Button label="Join" primary disabled={busy} onPress={() => void answer(invite, true)} />
        <Button label="Decline" disabled={busy} onPress={() => void answer(invite, false)} />
      </View>
    </View>)}
  </View>;
}

/** What others on this Mint let you hear along with, on Home. */
export function ListeningNow({ screen: { client, offline, go, notify, ...screen }, only }: { screen: ScreenProps; /** On this member's own page. */ only?: string }) {
  const player = screen.player as NativePlayer;
  const store = useContext(PeopleContext)?.store, listening = (usePeople()?.listening ?? []).filter(({ userId }) => !only || userId === only), along = alongFor(client);
  const person = useSyncExternalStore(along.subscribe, () => along.person);
  if (!listening.length || offline) return null;
  async function press({ userId, name, jamCode }: Listening) {
    if (person === userId) {
      leaveAlong(client, player);
      if (player.playing && !player.device) player.toggle();
      return;
    }
    if (jamCode) return go({ kind: "social", id: "jam", code: jamCode, title: "Jams & Blends" });
    if (remote.inJam) return notify("Leave your Jam first.");
    try { if (!await store!.stillPlaying(userId)) return notify(`${name} isn’t playing right now.`); }
    catch (error) { return notify(message(error)); }
    // The music moves here from another device of yours.
    if (player.device && player.playing) void control(client, player.device.id, "pause").catch(() => {});
    along.join(userId);
  }
  return <View style={{ gap: 10, marginBottom: 18 }}>
    <Text accessibilityRole="header" style={s.title}>Listening now</Text>
    {listening.map(item => <View key={item.userId} style={[s.row, { gap: 12 }]}>
      <View>
        <Art uri={client.url(item.track.artworkUrl)} size={56} radius={8} />
        <Avatar person={item} size={26} style={{ position: "absolute", right: -5, bottom: -5, borderWidth: 2, borderColor: colors.bg }} />
      </View>
      <View style={{ flex: 1, gap: 2, marginLeft: 4 }}>
        <Text numberOfLines={1} style={s.hint} {...only ? {} : { accessibilityRole: "link", onPress: () => go({ kind: "member", id: item.userId, title: item.name }) }}>{item.name}{item.jamCode ? " · in a Jam" : ""}</Text>
        <Text numberOfLines={1} style={s.name}>{item.track.title}</Text>
        <ArtistLine explicit={item.track.explicit} style={s.hint}>{item.track.artist}</ArtistLine>
      </View>
      <Button label={person === item.userId ? "Stop" : "Join"} spoken={`${person === item.userId ? "Stop listening" : "Listen"} with ${item.name}`} primary={person !== item.userId} onPress={() => void press(item)} />
    </View>)}
  </View>;
}

/** Finds a member by name and asks them into this Jam, Blend or playlist; they see it on Home. */
export function InviteByName({ kind, id, inside, ask: send }: { id: string; inside: readonly Person[] } & (
  { kind: "jam" | "blend"; ask?: undefined } | { kind: "playlist"; /** A playlist can also be shared by email. */ ask(person: { userId: string } | { email: string }): Promise<unknown> })) {
  const context = useContext(PeopleContext);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<{ query: string; people?: Person[]; error?: string }>();
  const [state, setState] = useState<Record<string, "asking" | "asked">>({});
  const [problem, setProblem] = useState("");
  const wanted = query.trim(), client = context?.client, email = !!send && wanted.includes("@");
  useEffect(() => {
    if (!client || wanted.length < 2 || email) return;
    let active = true;
    const timer = setTimeout(() => {
      // Not client.request(), which would keep every search on the phone.
      client.fetch(`/api/music/users/search?q=${encodeURIComponent(wanted)}`).then(async response => {
        if (!response.ok) throw new Error("Couldn’t search. Try again.");
        const { users } = await response.json() as { users: { id: string; name: string }[] };
        if (active) setFound({ query: wanted, people: users.map(user => ({ userId: user.id, name: user.name })) });
      }).catch(error => { if (active) setFound({ query: wanted, error: message(error) }); });
    }, 300);
    return () => { active = false; clearTimeout(timer); };
  }, [client, wanted, email]);
  if (!context) return null;
  async function ask({ userId }: Person) {
    const mark = (now?: "asking" | "asked") => setState(old => {
      const { [userId]: _, ...rest } = old;
      return now ? { ...rest, [userId]: now } : rest;
    });
    setProblem("");
    mark("asking");
    try { await (kind === "playlist" ? send!({ userId }) : context!.store.invite(kind, id, userId)); mark("asked"); }
    catch (error) { setProblem(message(error)); mark(); }
  }
  async function askEmail() {
    setProblem("");
    try { await send!({ email: wanted }); setQuery(""); }
    catch (error) { setProblem(message(error)); }
  }
  const hint = send ? "Invite by name or email" : "Invite someone by name";
  const shown = wanted.length >= 2 && found?.query === wanted ? found : undefined;
  return <View style={s.stack}>
    <TextInput style={s.input} value={query} onChangeText={setQuery} accessibilityLabel={hint} placeholder={hint}
      placeholderTextColor={colors.muted} autoCorrect={false} autoCapitalize="none" maxLength={send ? 320 : 100} returnKeyType="search" />
    {email && <Button label="Invite by email" primary onPress={() => void askEmail()} />}
    {wanted.length >= 2 && !email && !shown && <Text style={s.hint}>Searching…</Text>}
    {shown?.people?.length === 0 && <Text style={s.hint}>No one here has that name.</Text>}
    {!!(problem || shown?.error) && <Text accessibilityRole="alert" style={s.hint}>{problem || shown?.error}</Text>}
    {shown?.people?.map(person => {
      const now = inside.some(one => one.userId === person.userId) ? "in" : state[person.userId];
      const label = now === "in" ? "Already in" : now === "asked" ? "Invited" : now ? "Inviting…" : "Invite";
      return <View key={person.userId} style={s.row}>
        <Avatar person={person} size={36} />
        <Text numberOfLines={1} style={[s.name, { flex: 1 }]}>{person.name}</Text>
        <Pressable accessibilityRole="button" accessibilityLabel={`${label} ${person.name}`} disabled={!!now} onPress={() => void ask(person)}
          style={({ pressed }) => [{ minHeight: 44, justifyContent: "center", paddingHorizontal: 18, borderRadius: 22, backgroundColor: now ? "transparent" : colors.raised }, pressed && { opacity: 0.6 }]}>
          <Text style={{ color: now ? colors.muted : colors.text, fontWeight: "700" }}>{label}</Text>
        </Pressable>
      </View>;
    })}
  </View>;
}

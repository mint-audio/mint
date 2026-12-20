// A member's own page as on the web: their photo and name, who they follow, the playlists they show and what they listen to most.
import React, { useCallback, useContext, useEffect, useRef, useState } from "react";
import { ActivityIndicator, FlatList, Pressable, ScrollView, View } from "react-native";
import { useFocusEffect } from "@react-navigation/native";
import { coverUrls, plural } from "@mint/client/library";
import { artistPlayerId } from "@mint/client/playback";
import type { CollectionList } from "@mint/client";
import {
  aroundApi, aroundEmpty, aroundTitle, canShow, emptyProfile, findPeopleApi, followApi, followersText, followingText, playlistsText, profileApi, readFound, readPeople, readProfile,
  everyoneApi, memberText, PEOPLE, SHOW_PLAYLISTS, type Around, type Member,
} from "@mint/client/profiles";
import { playlistPath, playlists as allPlaylists } from "../features/library/data";
import { Failure, message } from "../features/library/hooks";
import { s as list } from "../features/library/styles";
import { Avatar, PeopleContext } from "../features/social/avatar";
import { ListeningNow } from "../features/social/people";
import { usePage } from "../hooks/useRequest";
import type { ScreenProps } from "../types";
import { CardGrid, Cards } from "../ui/cards";
import { Check, Globe, Pencil, Share, UserPlus } from "../ui/icons";
import { Heading, Pill } from "../ui/headers";
import { SearchPill } from "../ui/primitives";
import { sharePage } from "../ui/share";
import { Sheet, useSheet } from "../ui/sheets";
import { Switch } from "../ui/switch";
import { Text } from "../ui/text";
import { colors as c, styles as themed } from "../ui/theme";

const gone = { error: "Couldn’t load this page. Try again." };

/** Follows or stops following. `changed` says so to the page that counts them. */
export function useFollow(screen: ScreenProps, person: Pick<Member, "userId" | "following">, changed?: () => void) {
  const [wanted, setWanted] = useState<boolean>(), [busy, setBusy] = useState(false), on = wanted ?? person.following;
  useEffect(() => setWanted(undefined), [person.following]);
  const press = async () => {
    setBusy(true); setWanted(!on);
    try { await screen.client.request(followApi(person.userId), on ? "DELETE" : "PUT"); changed?.(); }
    catch (error) { setWanted(on); screen.notify(message(error)); }
    finally { setBusy(false); }
  };
  return { on, off: busy || screen.offline, press: () => void press() };
}

function FollowPill({ screen, person, changed }: { screen: ScreenProps; person: Pick<Member, "userId" | "following">; changed?: () => void }) {
  const { on, off, press } = useFollow(screen, person, changed);
  return <Pill label={on ? "Following" : "Follow"} active={on} disabled={off} onPress={press}
    icon={on ? <Check size={16} color={c.ink} strokeWidth={2.6} /> : <UserPlus size={16} color={c.strong} strokeWidth={2.2} />} />;
}

export function PersonRow({ screen, person, changed }: { screen: ScreenProps; person: Member; changed?: () => void }) {
  return <View style={st.row}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${person.name}, ${person.me ? "you" : followersText(person.followers)}`} onPress={() => screen.go({ kind: "member", id: person.userId, title: person.name })}
      style={({ pressed }) => [st.open, pressed && { opacity: 0.6 }]}>
      <Avatar person={person} size={48} />
      <View style={{ flex: 1 }}>
        <Text numberOfLines={1} style={st.name}>{person.name}</Text>
        <Text numberOfLines={1} style={st.quiet}>{memberText(person)}</Text>
      </View>
    </Pressable>
    {!person.me && <FollowPill screen={screen} person={person} changed={changed} />}
  </View>;
}

/** People whose name starts with what was typed, for Search. With `only` they are the whole page. */
export function PeopleMatches({ screen, typed, only }: { screen: ScreenProps; typed: string; only?: boolean }) {
  const path = findPeopleApi(typed), found = usePage<unknown>(screen.client, path, true);
  const people = path && found.data ? readFound(found.data).people : undefined;
  if (!only) return people?.length ? <View><Heading title="People" />{people.slice(0, 3).map(person => <PersonRow key={person.userId} screen={screen} person={person} />)}</View> : null;
  return <FlatList keyboardShouldPersistTaps="handled" data={people ?? []} keyExtractor={person => person.userId} contentContainerStyle={{ paddingVertical: 8 }}
    renderItem={({ item }) => <PersonRow screen={screen} person={item} />}
    ListEmptyComponent={found.failed ? <View style={{ padding: 16 }}><Failure error="Couldn’t search. Try again." retry={found.retry} /></View>
      : path && !people ? <ActivityIndicator style={{ margin: 24 }} color={c.mint} /> : <Heading title={path ? "No matches" : "Keep typing"} subtitle={path ? "No one here has that name." : undefined} />} />;
}

/** Everybody on this Mint. */
export function PeoplePage({ screen }: { screen: ScreenProps }) {
  const page = usePage<unknown>(screen.client, everyoneApi), all = page.data ? readPeople(page.data).people : undefined, [typed, setTyped] = useState("");
  const name = typed.trim().toLowerCase(), people = all?.filter(person => ` ${person.name.toLowerCase()}`.includes(` ${name}`));
  return <FlatList data={people ?? []} keyExtractor={person => person.userId} keyboardShouldPersistTaps="handled" contentContainerStyle={{ paddingVertical: 8 }} refreshing={!!page.refreshing} onRefresh={page.retry}
    ListHeaderComponent={<View style={{ paddingHorizontal: 16, paddingBottom: 8, gap: 12 }}><Text style={[st.quiet, { lineHeight: 20 }]}>{PEOPLE.detail}</Text>
      {(all?.length ?? 0) > 8 && <SearchPill value={typed} onChange={setTyped} placeholder="Find somebody" />}</View>}
    renderItem={({ item }) => <PersonRow screen={screen} person={item} changed={page.retry} />}
    ListFooterComponent={all?.length === 1 ? <Text style={[st.quiet, { padding: 16 }]}>{PEOPLE.alone}</Text> : null}
    ListEmptyComponent={page.failed ? <View style={{ padding: 16 }}><Failure error={gone.error} retry={page.retry} /></View> : all ? <Heading title="No one here has that name." /> : <ActivityIndicator color={c.mint} />} />;
}

/** The faces of the others here, where Search has nothing to look for yet. */
export function PeopleStrip({ screen }: { screen: ScreenProps }) {
  const page = usePage<unknown>(screen.client, everyoneApi, true), others = page.data ? readPeople(page.data).people.filter(({ me }) => !me) : [];
  if (!others.length) return null;
  return <View accessibilityLabel={PEOPLE.title} style={{ marginBottom: 32 }}>
    <View style={{ flexDirection: "row", alignItems: "center" }}><Text accessibilityRole="header" style={st.section}>{PEOPLE.title}</Text>
      <Pressable accessibilityRole="button" accessibilityLabel="See everyone" hitSlop={10} onPress={() => screen.go({ kind: "people", title: PEOPLE.title })}><Text style={st.count}>See all</Text></Pressable></View>
    <ScrollView horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" style={{ marginHorizontal: -16 }} contentContainerStyle={{ paddingHorizontal: 16, gap: 14, paddingTop: 12 }}>
      {others.slice(0, 20).map(person => <Pressable key={person.userId} accessibilityRole="button" accessibilityLabel={`${person.name}, ${memberText(person)}`} onPress={() => screen.go({ kind: "member", id: person.userId, title: person.name })}
        style={({ pressed }) => [{ width: 76, alignItems: "center", gap: 8 }, pressed && { opacity: 0.6 }]}><Avatar person={person} size={72} /><Text numberOfLines={1} style={[st.name, { fontSize: 13 }]}>{person.name}</Text></Pressable>)}
    </ScrollView>
  </View>;
}

/** Your playlists, each with a switch. */
function ChoosePlaylists({ screen, close }: { screen: ScreenProps; close(): void }) {
  const page = usePage<Partial<CollectionList>>(screen.client, allPlaylists), [set, setSet] = useState<Record<string, boolean>>({});
  const mine = page.data?.collections?.filter(canShow);
  const change = async (id: string, shown: boolean) => {
    setSet(old => ({ ...old, [id]: shown }));
    try { await screen.client.request(playlistPath(id), "PATCH", { action: "profile", shown }); }
    catch (error) { setSet(old => ({ ...old, [id]: !shown })); screen.notify(message(error)); }
  };
  return <Sheet close={close} title={SHOW_PLAYLISTS.title}>
    <View style={{ paddingHorizontal: 20, paddingBottom: 12, gap: 8 }}>
      <Text style={[st.quiet, { marginBottom: 8, lineHeight: 20 }]}>{SHOW_PLAYLISTS.detail}</Text>
      {!mine ? page.failed ? <Failure error={gone.error} retry={page.retry} /> : <ActivityIndicator color={c.mint} /> : !mine.length && <Text style={st.quiet}>{SHOW_PLAYLISTS.none}</Text>}
      {mine?.map(({ id, title, onProfile }) => <View key={id} style={{ flexDirection: "row", alignItems: "center", minHeight: 52, gap: 16 }}>
        <Text numberOfLines={1} style={[st.name, { flex: 1 }]}>{title}</Text>
        <Switch accessibilityLabel={`${title} is public`} value={set[id] ?? !!onProfile} disabled={screen.offline} onValueChange={on => void change(id, on)} />
      </View>)}
    </View>
  </Sheet>;
}

export function ProfilePage({ screen }: { screen: ScreenProps }) {
  const { client, route, go, offline } = screen, id = route.id ?? "", page = usePage<unknown>(client, profileApi(id)), profile = page.data ? readProfile(page.data) : undefined;
  const open = useSheet(), known = useContext(PeopleContext);
  const { retry } = page;
  // Back from a list or a playlist, what changed there shows here.
  const opened = useRef(false);
  useFocusEffect(useCallback(() => { if (opened.current) retry(); opened.current = true; void known?.store.load(); }, [id]));
  if (!profile) return <View style={list.list}>{page.failed || profile === null ? <Failure error={gone.error} retry={retry} /> : <ActivityIndicator color={c.mint} accessibilityLabel="Loading the profile" />}</View>;
  const { me, name, playlists, artists, followers, follows } = profile;
  const share = sharePage(screen, { kind: "member", id }, name);
  const choose = () => open(close => <ChoosePlaylists screen={screen} close={() => { close(); retry(); }} />);
  const around = (kind: Around, text: string) => <Pressable accessibilityRole="button" hitSlop={10} onPress={() => go({ kind: "member", id, page: kind, title: aroundTitle(kind, me ? "" : name) })}
    style={({ pressed }) => pressed && { opacity: 0.6 }}><Text style={st.count}>{text}</Text></Pressable>;
  const tiles = playlists.map(playlist => ({ kind: "playlist" as const, id: playlist.id, title: playlist.title, subtitle: playlist.description || plural(playlist.songs, "song"), imageUrl: coverUrls(playlist)[0], artworkUrls: coverUrls(playlist) }));
  return <CardGrid screen={screen} tiles={tiles} header={<>
    <View style={st.head}>
      <Avatar person={{ userId: id, name }} size={144} />
      <Text accessibilityRole="header" numberOfLines={2} style={st.title}>{name}</Text>
      <View style={st.counts}>
        {!!playlists.length && <Text style={st.quiet}>{playlistsText(playlists.length)}  ·</Text>}
        {around("followers", followersText(followers))}<Text style={st.quiet}>·</Text>{around("following", followingText(follows))}
      </View>
      <View style={st.actions}>
        {me ? <><Pill label="Who sees your playlists" icon={<Globe size={16} color={c.strong} strokeWidth={2.2} />} disabled={offline} onPress={choose} />
          <Pill label="Edit profile" icon={<Pencil size={16} color={c.strong} strokeWidth={2.2} />} onPress={() => go({ kind: "settings", title: "Settings" })} /></>
          : <FollowPill screen={screen} person={profile} changed={retry} />}
        {share && <Pill label="Share" icon={<Share size={16} color={c.strong} strokeWidth={2.2} />} onPress={share} />}
      </View>
    </View>
    {!me && <View style={{ paddingHorizontal: 16 }}><ListeningNow screen={screen} only={id} /></View>}
    {!!artists.length && <Cards screen={screen} title="Top artists this month" tiles={artists.map(artist => ({ kind: "artist" as const, id: artistPlayerId(artist.name), title: artist.name, imageUrl: artist.artworkUrl, subtitle: "Artist" }))} />}
    {playlists.length ? <Heading title="Playlists" /> : <View style={st.empty}>
      <Text style={[st.quiet, { fontSize: 15, lineHeight: 22 }]}>{emptyProfile(me, name)}</Text>
    </View>}
  </>} />;
}

/** Who follows someone, or whom they follow. */
export function AroundPage({ screen }: { screen: ScreenProps }) {
  const around: Around = screen.route.page === "following" ? "following" : "followers";
  const page = usePage<unknown>(screen.client, aroundApi(screen.route.id ?? "", around)), answer = page.data ? readPeople(page.data) : undefined;
  return <FlatList data={answer?.people ?? []} keyExtractor={person => person.userId} contentContainerStyle={{ paddingVertical: 8 }} refreshing={!!page.refreshing} onRefresh={page.retry}
    renderItem={({ item }) => <PersonRow screen={screen} person={item} />}
    ListEmptyComponent={answer ? <Heading title={aroundEmpty(around, answer.name === undefined)} /> : page.failed ? <View style={{ padding: 16 }}><Failure error={gone.error} retry={page.retry} /></View> : <ActivityIndicator color={c.mint} />} />;
}

export const st = themed(() => ({
  row: { flexDirection: "row", alignItems: "center", gap: 12, paddingHorizontal: 16, minHeight: 68 },
  open: { flex: 1, flexDirection: "row", alignItems: "center", gap: 14, minHeight: 60 },
  name: { color: c.text, fontSize: 16, fontWeight: "600" },
  quiet: { color: c.muted, fontSize: 14 },
  count: { color: c.text, fontSize: 14, fontWeight: "600" },
  head: { alignItems: "center", paddingHorizontal: 16, paddingTop: 8, paddingBottom: 24, gap: 10 },
  section: { flex: 1, color: c.text, fontSize: 20, fontWeight: "700" },
  title: { color: c.strong, fontSize: 34, fontWeight: "800", textAlign: "center", marginTop: 6 },
  counts: { flexDirection: "row", alignItems: "center", flexWrap: "wrap", justifyContent: "center", gap: 8 },
  actions: { flexDirection: "row", flexWrap: "wrap", justifyContent: "center", gap: 10, marginTop: 8 },
  empty: { margin: 16, padding: 18, gap: 14, borderRadius: 20, alignItems: "flex-start", backgroundColor: c.raised },
}));

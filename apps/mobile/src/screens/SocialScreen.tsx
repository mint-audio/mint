import { HERE } from "../desktop/bridge";
import React, { useContext, useEffect, useRef, useState } from "react";
import { ActivityIndicator, FlatList, Pressable, ScrollView, View } from "react-native";
import { Switch } from "../ui/switch";
import { Text } from "../ui/text";
import type { ScreenProps } from "../types";
import { Art, ArtistLine, Button, IconButton } from "../ui/primitives";
import { Tabs } from "../ui/headers";
import { colors } from "../ui/theme";
import { canAdd, canControl, canEdit, nextHost, normalizeCode, type JamPreview } from "../../../web/src/browser/jam-state";
import { JamContext, reason } from "../features/social/jam";
import { moveBy, removal } from "../features/social/actions";
import { Avatar } from "../features/social/avatar";
import { confirm } from "../features/library/hooks";
import { Invite, Join, People, s } from "../features/social/controls";
import { StartJam } from "../features/social/JamSheet";
import { InviteByName } from "../features/social/people";
import Blends from "../features/social/Blends";

/** A code or link shows whose Jam it is before joining. */
function JoinJam({ client, code }: { client: ScreenProps["client"]; /** From an invite link. */ code?: string }) {
  const { post, busy, error, listenHere } = useContext(JamContext)!;
  const [found, setFound] = useState<JamPreview & { code: string }>();
  const [finding, setFinding] = useState(false);
  const [problem, setProblem] = useState<string>();
  async function find(code: string) {
    setFinding(true);
    setFound(undefined);
    setProblem(undefined);
    try { setFound({ ...await client.request<JamPreview>(`/api/jams/preview/${encodeURIComponent(code)}`), code }); }
    catch (e) {
      if ((e as { status?: number })?.status !== 404) setProblem(reason(e));
      else if (reason(e) === "Jam not found.") setProblem("This Jam has ended or its code changed. Ask for a new invite.");
      // An older server can't show whose Jam it is.
      else await post("join", { code });
    }
    finally { setFinding(false); }
  }
  useEffect(() => { if (code) void find(code); }, [code]);
  function join(listen: boolean) {
    if (!found) return;
    listenHere(found.id, listen);
    void post("join", { code: found.code }).then(view => { if (view) listenHere(view.id, listen); });
  }
  const host = found?.members.find(member => member.userId === found.hostId);
  return <View style={s.stack}>
    <Join kind="Jam" busy={busy || finding || !!error} submit={code => void find(code)} />
    {finding && <ActivityIndicator accessibilityLabel="Finding the Jam" color={colors.mint} />}
    {problem && <Text accessibilityLiveRegion="polite" style={s.hint}>{problem}</Text>}
    {found && <>
      <Text style={s.title}>{found.name}</Text>
      {host && <Text style={s.hint}>Hosted by {host.name}</Text>}
      <People people={found.members} />
      <Button label="Listen here too" primary disabled={busy} onPress={() => join(true)} />
      {found.guestsCanAdd && <>
        <Button label="Just add songs" disabled={busy} onPress={() => join(false)} />
        <Text style={s.hint}>In the same room? Add songs while another device plays them.</Text>
      </>}
    </>}
  </View>;
}

export function Jams({ client, route, player, go }: ScreenProps) {
  const { jam, post, add, busy, error, retry, silent, elsewhere, listenHere } = useContext(JamContext)!;
  const [track] = useState(player.current);
  // The link's own Jam stays this one, even when its host changes the code.
  const here = useRef(false), invited = route.code && normalizeCode(route.code);
  if (jam && normalizeCode(jam.code) === invited) here.current = true;
  const warning = error && <View style={s.card}>
    <Text style={s.hint}>{error}</Text>
    <Button label="Try again" onPress={retry} disabled={busy} />
  </View>;
  if (!jam) return <ScrollView contentContainerStyle={s.page} keyboardShouldPersistTaps="handled">
      <View style={s.card}>
        <Text style={s.title}>Listen together</Text>
        <Text style={s.hint}>Share a live queue with up to 32 people. Everyone hears the same song at the same time.</Text>
        <StartJam />
        <JoinJam client={client} code={route.code} />
      </View>
  </ScrollView>;
  const control = canControl(jam);
  const active = jam.queue.find(e => e.entryId === jam.playback.entryId);
  const next = nextHost(jam), end = next ? "End for everyone" : "End Jam";
  return <FlatList data={jam.queue} keyExtractor={item => String(item.entryId)} contentContainerStyle={s.page}
    keyboardShouldPersistTaps="handled" ListHeaderComponent={<View style={s.stack}>
      {warning}
      {!!invited && !here.current && <View style={s.card}>
        <Text style={s.name}>You’re invited to another Jam</Text>
        <Text style={s.hint}>{jam.isHost && !next ? "Joining it ends the Jam you’re hosting." : "Joining it leaves the Jam you’re in."}</Text>
        <Button label="See the invite" primary disabled={busy} onPress={() => post(jam.isHost && !next ? "end" : "leave")} />
      </View>}
      <View style={s.card}>
        <Invite kind="Jam" server={client.server} name={jam.name} code={jam.code} busy={busy}
          rename={jam.isHost ? name => post("settings", { name }) : undefined}
          rotate={jam.isHost ? () => post("code", { rotate: true }) : undefined} />
        <InviteByName kind="jam" id={jam.id} inside={jam.members} />
        <View style={s.row}>
          <View style={{ flex: 1 }}>
            <Text style={s.name}>Play on this {HERE}</Text>
            {silent && <Text style={s.hint}>{elsewhere ? `Playing on ${elsewhere}. Only one of your devices plays.` : "Off. You can still add songs."}</Text>}
          </View>
          <Switch accessibilityLabel={`Play on this ${HERE}`} value={!silent} onValueChange={on => listenHere(jam.id, on)} />
        </View>
        {jam.isHost && ([["guestsCanAdd", "Guests can add songs"], ["visitorsCanAdd", "Friends without Mint can add songs"], ["guestsCanControl", "Guests can control playback"]] as const).map(([key, label]) => {
          if (key === "visitorsCanAdd" && (!jam.settings.guestsCanAdd || jam.settings.visitorsCanAdd === undefined)) return null;
          return <View key={key} style={s.row}>
            <View style={{ flex: 1 }}>
              <Text style={s.name}>{label}</Text>
              {key === "visitorsCanAdd" && <Text style={s.hint}>They scan the code and type a name. They can’t listen.</Text>}
            </View>
            <Switch accessibilityLabel={label} value={jam.settings[key]} disabled={busy}
              onValueChange={value => void post("settings", { [key]: value })} />
          </View>;
        })}
        <Text style={s.hint}>{jam.members.length} / 32 listening</Text>
        {jam.members.map(member => <View style={s.row} key={member.userId}>
          <Avatar person={member} size={32} />
          <Text style={[s.name, { flex: 1 }]}>{member.name}{member.userId === jam.hostId && " · Host"}</Text>
          {jam.isHost && member.userId !== jam.hostId &&
            <IconButton name="person-remove-outline" label={`Remove ${member.name}`} onPress={() =>
              confirm(`Remove ${member.name}?`, "They’ll leave this Jam, and the invite code changes so they can’t rejoin with the old one.", "Remove",
                () => post(`members/${encodeURIComponent(member.userId)}/remove`))} />}
        </View>)}
        {(!jam.isHost || next) && <Button label="Leave Jam" disabled={busy} onPress={() => confirm("Leave Jam?",
          next ? `The music goes on and ${next.name} becomes the host.` : "You’ll stop listening with the group.", "Leave Jam", () => post("leave"))} />}
        {jam.isHost && <Button label={end} disabled={busy} onPress={() => confirm(`${end}?`, "Playback will stop for everyone.", end, () => post("end"))} />}
      </View>
      {canAdd(jam) ? <View style={s.card}>
        {track && !active && <>
          <Text style={s.name}>{track.title} · {track.artist}</Text>
          <View style={s.wrap}>
            <Button label="Add to Jam" primary onPress={() => add([track])} />
            <Button label="Play next" onPress={() => add([track], { next: true })} />
          </View>
        </>}
        <Button label="Find songs" onPress={() => go({ kind: "search" })} />
      </View> : <Text style={s.hint}>Only the host can add songs.</Text>}
      <Text style={s.title}>Queue · {jam.queue.length}</Text>
    </View>}
    renderItem={({ item, index }) => {
      const entryId = item.entryId;
      const move = (by: number) => post("queue", moveBy(entryId, by));
      return <View style={s.row}>
        <Pressable style={[s.row, { flex: 1 }]} accessibilityRole="button" disabled={!control}
          onPress={() => post("playback", { action: "jump", entryId })}>
          <Art size={44} uri={client.url(item.artworkUrl)} />
          <View style={{ flex: 1 }}>
            <Text numberOfLines={1} style={active === item ? s.accent : s.name}>{item.title}</Text>
            <ArtistLine explicit={item.explicit} style={s.hint}>{item.artist}</ArtistLine>
            <Text numberOfLines={1} style={s.hint}>By {item.addedBy.name}</Text>
          </View>
        </Pressable>
        {canEdit(jam, item, client.user.id) && <View style={{ flexDirection: "row" }}>
          {index > 0 && <IconButton name="chevron-up" label={`Move ${item.title} up`} onPress={() => move(-1)} />}
          {index + 1 < jam.queue.length && <IconButton name="chevron-down" label={`Move ${item.title} down`} onPress={() => move(1)} />}
          <IconButton name="close" label={`Remove ${item.title}`} onPress={() => post("queue", removal(entryId))} />
        </View>}
      </View>;
    }} />;
}

export default function Social(screen: ScreenProps) {
  const [blends, setBlends] = useState(screen.route.id === "blendInvite");
  if (screen.offline) return <View style={s.page}><Text style={s.hint}>Connect to Mint to use Jams and Blends.</Text></View>;
  return <View style={{ flex: 1 }}>
    <View><Tabs labels={["Jams", "Blends"]} active={blends ? 1 : 0} select={tab => setBlends(tab === 1)} /></View>
    {blends ? <Blends {...screen} /> : <Jams {...screen} route={screen.route.id === "jam" ? screen.route : { ...screen.route, code: undefined }} />}
  </View>;
}

// Enhance on a playlist's page, as on the web: songs that fit, mixed in until they are added or turned off again.
import React, { useEffect, useRef, useState } from "react";
import { ActivityIndicator, View } from "react-native";
import { ENHANCE, enhanceApi, enhanceKey, enhancePicks, enhanceText, readEnhanced, type Enhanced } from "@mint/client/enhance";
import type { Client, Track } from "../../types";
import { Sparkles } from "../../ui/icons";
import { Button } from "../../ui/primitives";
import { Text } from "../../ui/text";
import { colors as c } from "../../ui/theme";
import { row, type Song } from "./data";
import { s } from "./styles";

/** `songs` are the whole playlist once `ready`. The choice and the suggestions are remembered on this device. */
export function useEnhance(client: Client, id: string, songs: readonly Track[], ready: boolean) {
  const key = enhanceKey(id);
  const [stored, setStored] = useState<Enhanced<Track>>(() => readEnhanced(id && client.read(key)));
  const [failed, setFailed] = useState(false), [turn, setTurn] = useState(0);
  const latest = useRef(songs);
  latest.current = songs;
  const commit = (next: Enhanced<Track>) => { setStored(next); client.write(key, next); };
  const wanted = stored.on && ready && !stored.picks.length && songs.length > 0;
  useEffect(() => {
    if (!wanted) return;
    let active = true;
    const now = latest.current;
    client.request<unknown>(enhanceApi(now, turn > 0)).then(answer => {
      if (!active) return;
      const picks = enhancePicks<Song>(answer, now, stored.hidden, now.length, turn > 0).map(({ track, reason }) => ({ track: row(track).track, reason }));
      setFailed(!picks.length);
      if (picks.length) commit({ ...stored, picks });
    }).catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [wanted, turn, client, key]);
  const here = new Set(songs.map(song => song.id));
  return {
    on: stored.on, failed: stored.on && failed, loading: wanted && !failed || stored.on && !ready,
    picks: stored.on && ready ? stored.picks.filter(pick => !here.has(pick.track.id)) : [],
    set(on: boolean) { setFailed(false); commit({ ...stored, on, picks: [] }); },
    refresh() { setFailed(false); setTurn(value => value + 1); commit({ ...stored, picks: [] }); },
    drop(trackIds: readonly string[], hide: boolean) {
      commit({ ...stored, hidden: hide ? [...stored.hidden, ...trackIds] : stored.hidden, picks: stored.picks.filter(pick => !trackIds.includes(pick.track.id)) });
    },
  };
}

export function EnhancePanel({ enhance, canEdit, busy, keep }: { enhance: ReturnType<typeof useEnhance>; canEdit: boolean; busy: boolean; keep(): void }) {
  const { picks, loading, failed } = enhance;
  return <View accessibilityLabel="Enhance" style={[s.panel, { backgroundColor: c.raised, borderRadius: 20, padding: 16 }]}>
    <View style={[s.row, { alignItems: "flex-start" }]}>
      {loading ? <ActivityIndicator color={c.mint} /> : <Sparkles size={22} color={c.mint} />}
      <View style={s.grow}><Text style={s.name}>{ENHANCE.title}</Text><Text style={[s.muted, { lineHeight: 20 }]}>{enhanceText(picks.length, loading, failed)}</Text></View>
    </View>
    <View style={s.wrap}>
      {canEdit && picks.length > 0 && <Button primary label={ENHANCE.keep} disabled={busy} onPress={keep} />}
      <Button label={ENHANCE.refresh} disabled={loading || busy} onPress={enhance.refresh} />
      <Button label={ENHANCE.off} onPress={() => enhance.set(false)} />
    </View>
  </View>;
}

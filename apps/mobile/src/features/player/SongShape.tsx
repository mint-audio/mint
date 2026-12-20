// What Mint measured about the song in the player: its parts for the seek bar, and the beat the cover moves to.
import React, { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Animated, Easing, StyleSheet, View } from "react-native";
import { followBeats, songShape, type SongShape } from "../../../../../packages/client/src/song-shape.ts";
import { useReduceMotion } from "../../hooks/useReduceMotion";
import { usePage } from "../../hooks/useRequest";
import { Glow } from "../../ui/wash";
import type { Client } from "../../types";
import type { NativePlayer } from "./engine";

/** Nothing while it loads, offline, or for a song that isn't measured yet: the player then looks as it always did. */
export function useSongShape(client: Client, id?: string): SongShape | null {
  const { data } = usePage<{ result: unknown }>(client, id ? `/api/player/analysis/${encodeURIComponent(id)}` : "");
  const result = data?.result;
  return useMemo(() => songShape(result), [result]);
}

/** The cover, breathing a little on the beat with a soft light behind it. Still for people who asked for less motion. */
export function BeatCover({ p, shape, active, size, children }: {
  p: NativePlayer; shape: SongShape | null; /** The cover is on screen and the song plays on this phone itself. */ active: boolean; size: number; children: ReactNode;
}) {
  const [pulse] = useState(() => new Animated.Value(0));
  const still = useReduceMotion();
  // Another device's position reaches the phone too late to keep time with.
  const beats = active && !still && !p.device ? shape?.beats : undefined;
  const follow = useRef<ReturnType<typeof followBeats>>(undefined);
  useEffect(() => {
    if (!beats?.length) return;
    const to = (toValue: number, duration: number) => Animated.timing(pulse, { toValue, duration, easing: Easing.out(Easing.quad), useNativeDriver: true, isInteraction: false });
    const mine = follow.current = followBeats(beats, strong => Animated.sequence([to(strong ? 1 : 0.5, 70), to(0, 380)]).start());
    return () => { mine.stop(); follow.current = undefined; pulse.stopAnimation(); pulse.setValue(0); };
  }, [beats, pulse]);
  const playing = p.playing && !p.loading;
  useEffect(() => { follow.current?.at(p.position, playing, p.speed); }, [beats, p.position, playing, p.speed]);
  const light = size * 1.5;
  return <View>
    <Animated.View pointerEvents="none" style={[StyleSheet.absoluteFill, { opacity: pulse.interpolate({ inputRange: [0, 1], outputRange: [0, 0.32] }) }]}>
      <Glow color="#ffffff" size={light} x={size / 2} y={size / 2} />
    </Animated.View>
    <Animated.View style={{ transform: [{ scale: pulse.interpolate({ inputRange: [0, 1], outputRange: [1, 1.02] }) }] }}>{children}</Animated.View>
  </View>;
}

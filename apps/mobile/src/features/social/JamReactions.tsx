import React, { useContext, useEffect, useRef, useState } from "react";
import { Animated, Easing, Pressable, StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import { useReduceMotion } from "../../hooks/useReduceMotion";
import { JamContext } from "./jam";
import { styles as themed } from "../../ui/theme";

function Float({ emoji, left, still, done }: { emoji: string; left: number; still: boolean; done(): void }) {
  const [at] = useState(() => new Animated.Value(0));
  useEffect(() => {
    const rise = Animated.timing(at, { toValue: 1, duration: still ? 1600 : 2400, easing: Easing.out(Easing.quad), useNativeDriver: true, isInteraction: false });
    rise.start(({ finished }) => { if (finished) done(); });
    return () => rise.stop();
  }, []);
  return <Animated.Text style={[s.float, { left: `${left}%`, opacity: at.interpolate({ inputRange: [0, 0.15, 0.7, 1], outputRange: [0, 1, 1, 0] }) },
    !still && { transform: [{ translateY: at.interpolate({ inputRange: [0, 1], outputRange: [16, -300] }) },
      { scale: at.interpolate({ inputRange: [0, 0.15, 1], outputRange: [0.5, 1.1, 1] }) }] }]}>{emoji}</Animated.Text>;
}

/** Under the cover while others are in the Jam: five emoji, which float up over the cover on everyone's screen. `buttons` off only shows them. */
export function JamReactions({ open, buttons }: { open: boolean; buttons: boolean }) {
  const session = useContext(JamContext), jam = session?.jam;
  const [floating, setFloating] = useState<{ key: number; emoji: string; left: number }[]>([]);
  const still = useReduceMotion();
  const count = useRef(0);
  const offered = jam?.reactions && jam.members.length > 1 ? jam.reactions : undefined;
  const on = open && !!offered;
  const hear = useRef(session?.onReaction);
  hear.current = session?.onReaction;
  useEffect(() => {
    if (!on) return;
    const stop = hear.current!(emoji => {
      const key = count.current++;
      setFloating(shown => [...shown.slice(-15), { key, emoji, left: 6 + Math.random() * 78 }]);
    });
    return () => { stop(); setFloating([]); };
  }, [on]);
  if (!offered) return null;
  return <View style={s.over}>
    <View pointerEvents="none" accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={s.sky}>
      {floating.map(({ key, emoji, left }) => <Float key={key} emoji={emoji} left={left} still={still}
        done={() => setFloating(shown => shown.filter(one => one.key !== key))} />)}
    </View>
    {buttons && <View style={s.row}>
      {offered.map(emoji => <Pressable key={emoji} accessibilityRole="button" accessibilityLabel={`React with ${emoji}`} onPress={() => session!.react(emoji)}
        style={({ pressed }) => [s.button, pressed && { transform: [{ scale: 0.85 }] }]}>
        <Text style={s.emoji}>{emoji}</Text>
      </Pressable>)}
    </View>}
  </View>;
}

const s = themed(() => ({
  over: { zIndex: 1 },
  sky: { position: "absolute", left: 0, right: 0, top: 0, height: 0 },
  float: { position: "absolute", bottom: 0, fontSize: 38 },
  row: { flexDirection: "row", justifyContent: "center", gap: 6 },
  button: { width: 48, height: 44, alignItems: "center", justifyContent: "center" },
  emoji: { fontSize: 26 },
}));

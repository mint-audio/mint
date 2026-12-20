// One lyric line as a picture in the cover's colour, the same card the browser paints (packages/client/src/lyric-card.ts).
import React, { useEffect, useRef, useState } from "react";
import { ActivityIndicator, Alert, PixelRatio, Platform, useWindowDimensions, View } from "react-native";
import { Text } from "../../ui/text";
import { Image } from "expo-image";
import { File, Paths } from "expo-file-system";
import * as Sharing from "expo-sharing";
import Svg, { ClipPath, Defs, Image as SvgImage, LinearGradient, Rect, Stop, Text as SvgText } from "react-native-svg";
import { blurhashColor, CARD, lyricCard, type Rgb } from "../../../../../packages/client/src/lyric-card.ts";
import type { Client, Track } from "../../types";
import { Button } from "../../ui/primitives";
import { Sheet } from "../../ui/sheets";

export function LyricCardSheet({ client, track, line, close }: { client: Client; track: Track; line: string; close(): void }) {
  const uri = client.url(track.thumb);
  const svg = useRef<Svg>(null);
  const { height } = useWindowDimensions();
  // Drawing only starts once the cover has loaded or failed, so the colours don't jump.
  const [art, setArt] = useState<{ ok: boolean; color?: Rgb } | undefined>(uri ? undefined : { ok: false });
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!uri) return;
    let live = true;
    void Image.prefetch(uri, "memory-disk").catch(() => false)
      .then(async ok => ({ ok, color: ok ? blurhashColor(await Image.generateBlurhashAsync(uri, [1, 1]).catch(() => null)) : undefined }))
      .then(next => { if (live) setArt(next); });
    return () => { live = false; };
  }, [uri]);
  const share = async () => {
    setBusy(true);
    try {
      // Android draws in real pixels, iOS in points.
      const scale = Platform.OS === "ios" ? PixelRatio.get() : 1;
      const picture = await new Promise<string>((resolve, reject) => {
        if (!svg.current) return reject(new Error("The picture is not ready."));
        svg.current.toDataURL(resolve, { width: Math.round(CARD.width / scale), height: Math.round(CARD.height / scale) });
      });
      const file = new File(Paths.cache, "mint-lyric.png");
      file.create({ overwrite: true });
      file.write(picture, { encoding: "base64" });
      await Sharing.shareAsync(file.uri, { mimeType: "image/png", UTI: "public.png" });
      close();
    } catch {
      Alert.alert("Couldn’t share this lyric.", "Please try again.");
    } finally {
      setBusy(false);
    }
  };
  const tall = Math.min(380, height * 0.48), wide = tall * CARD.width / CARD.height;
  const card = art && lyricCard({ line, title: track.title, artist: track.artist, art: art.ok, color: art.color });
  const { x, y, size, radius } = CARD.art;
  return <Sheet close={close} title="Share lyric">
    <View style={{ alignItems: "center", gap: 20, paddingHorizontal: 24, paddingTop: 8, paddingBottom: 12 }}>
      <View accessible accessibilityRole="image" accessibilityLabel={`“${line}” from ${track.title}`}
        style={{ width: wide, height: tall, borderRadius: 16, overflow: "hidden", backgroundColor: "rgba(255,255,255,0.08)", justifyContent: "center" }}>
        {!card ? <ActivityIndicator color="#fff" /> : <Svg ref={svg} width={wide} height={tall} viewBox={`0 0 ${CARD.width} ${CARD.height}`}>
          <Defs>
            <LinearGradient id="cover" x1="0" y1="0" x2="0.5" y2="1"><Stop offset="0" stopColor={card.from} /><Stop offset="1" stopColor={card.to} /></LinearGradient>
            <ClipPath id="art"><Rect x={x} y={y} width={size} height={size} rx={radius} /></ClipPath>
          </Defs>
          <Rect width={CARD.width} height={CARD.height} fill="url(#cover)" />
          {art.ok && <SvgImage href={uri} x={x} y={y} width={size} height={size} preserveAspectRatio="xMidYMid slice" clipPath="url(#art)" />}
          {card.texts.map((text, i) => <SvgText key={i} x={text.x} y={text.y} fill="#fff" opacity={text.opacity} fontSize={text.size}
            fontWeight={text.weight} fontFamily={Platform.OS === "android" ? "sans-serif" : undefined}>{text.text}</SvgText>)}
        </Svg>}
      </View>
      <View style={{ alignSelf: "stretch" }}><Button primary label="Share" disabled={!card || busy} onPress={() => void share()} /></View>
      <Text style={{ color: "rgba(255,255,255,0.6)", fontSize: 13 }}>Hold any line to share that one.</Text>
    </View>
  </Sheet>;
}

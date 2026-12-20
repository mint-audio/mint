// The icons a plugin may name, drawn as Mint's own are: the theme's weight, or its pixels.
import React from "react";
import Svg, { Path } from "react-native-svg";
import type { FeatureIcon } from "@mint/client/feature-icons";
import { pixelPath } from "@mint/client/pixels";
import Bell from "lucide-react-native/icons/bell";
import Book from "lucide-react-native/icons/book-open";
import Bolt from "lucide-react-native/icons/zap";
import Calendar from "lucide-react-native/icons/calendar";
import Camera from "lucide-react-native/icons/camera";
import Chart from "lucide-react-native/icons/chart-column";
import Cloud from "lucide-react-native/icons/cloud";
import Compass from "lucide-react-native/icons/compass";
import Download from "lucide-react-native/icons/download";
import Drop from "lucide-react-native/icons/droplet";
import Eye from "lucide-react-native/icons/eye";
import Flame from "lucide-react-native/icons/flame";
import Flower from "lucide-react-native/icons/flower";
import Game from "lucide-react-native/icons/gamepad-2";
import Leaf from "lucide-react-native/icons/leaf";
import Lock from "lucide-react-native/icons/lock";
import Map from "lucide-react-native/icons/map";
import Medal from "lucide-react-native/icons/medal";
import Mic from "lucide-react-native/icons/mic";
import Picture from "lucide-react-native/icons/image";
import Puzzle from "lucide-react-native/icons/puzzle";
import Rain from "lucide-react-native/icons/cloud-rain";
import Settings from "lucide-react-native/icons/settings";
import Shield from "lucide-react-native/icons/shield";
import Snow from "lucide-react-native/icons/snowflake";
import Sprout from "lucide-react-native/icons/sprout";
import Star from "lucide-react-native/icons/star";
import Sun from "lucide-react-native/icons/sun";
import Tree from "lucide-react-native/icons/tree-deciduous";
import Trophy from "lucide-react-native/icons/trophy";
import Upload from "lucide-react-native/icons/upload";
import Wind from "lucide-react-native/icons/wind";
import { Check, Clock, Disc3, Gift, Headphones, Heart, Home, List, type LucideIcon, MicVocal, Moon, Music2, Pencil, Play, Plus, Radio, RefreshCw, Search, Shuffle, Sparkles, Trash2, User, Users } from "../../ui/icons";
import { worn } from "../../ui/theme";

function icon(Plain: LucideIcon, pixels?: string) {
  const path = pixels && pixelPath(pixels);
  return React.memo(function Icon(props: React.ComponentProps<LucideIcon>) {
    if (!path || !worn().layout.pixelIcons) return <Plain {...props} strokeWidth={props.strokeWidth ?? worn().iconWeight} />;
    const { size = 24, color = "currentColor", style } = props;
    return <Svg width={size} height={size} viewBox="0 0 12 12" style={style}><Path d={path} fill={color as string} /></Svg>;
  }) as unknown as LucideIcon;
}
export const FEATURE_GLYPHS: Record<FeatureIcon, LucideIcon> = {
  sprout: icon(Sprout, "sprout"), flower: icon(Flower, "flower"), leaf: icon(Leaf), tree: icon(Tree), sun: icon(Sun), moon: Moon, cloud: icon(Cloud), rain: icon(Rain), snow: icon(Snow), wind: icon(Wind),
  drop: icon(Drop, "droplet"), flame: icon(Flame), star: icon(Star), heart: Heart, sparkles: Sparkles, trophy: icon(Trophy), medal: icon(Medal), gift: Gift, calendar: icon(Calendar), clock: Clock,
  bell: icon(Bell, "bell"), music: Music2, disc: Disc3, headphones: Headphones, mic: icon(Mic), singer: MicVocal, radio: Radio, list: List, play: Play, shuffle: Shuffle, people: Users, person: User, home: Home, map: icon(Map),
  compass: icon(Compass), camera: icon(Camera), picture: icon(Picture), book: icon(Book), pencil: Pencil, trash: Trash2, plus: Plus, check: Check, settings: icon(Settings), shield: icon(Shield), lock: icon(Lock),
  eye: icon(Eye), download: icon(Download), upload: icon(Upload), refresh: RefreshCw, search: Search, chart: icon(Chart), bolt: icon(Bolt), game: icon(Game), puzzle: icon(Puzzle, "puzzle"),
};
export function FeatureGlyph({ icon: name, size = 20, color }: { icon: FeatureIcon; size?: number; color: string }) {
  const Icon = FEATURE_GLYPHS[name];
  return <Icon size={size} color={color} />;
}

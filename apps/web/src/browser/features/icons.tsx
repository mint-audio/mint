import { Bell, BookOpen, Calendar, Camera, ChartColumn, Check, Clock, Cloud, CloudRain, Compass, Disc3, Download, Droplet, Eye, Flame, Flower, Gamepad2, Gift, Headphones, Heart, House, Image, Leaf, List, Lock, Map, Medal,
  Mic, MicVocal, Moon, Music, Pencil, Play, Plus, Puzzle, Radio, RefreshCw, Search, Settings, Shield, Shuffle, Snowflake, Sparkles, Sprout, Star, Sun, Trash, TreeDeciduous, Trophy, Upload, User, Users, Wind, Zap, type LucideIcon } from "lucide-react";
import type { FeatureIcon } from "@mint/client/feature-icons";

const ICONS: Record<FeatureIcon, LucideIcon> = {
  sprout: Sprout, flower: Flower, leaf: Leaf, tree: TreeDeciduous, sun: Sun, moon: Moon, cloud: Cloud, rain: CloudRain, snow: Snowflake, wind: Wind, drop: Droplet, flame: Flame, star: Star, heart: Heart, sparkles: Sparkles,
  trophy: Trophy, medal: Medal, gift: Gift, calendar: Calendar, clock: Clock, bell: Bell, music: Music, disc: Disc3, headphones: Headphones, mic: Mic, singer: MicVocal, radio: Radio, list: List, play: Play, shuffle: Shuffle, people: Users, person: User,
  home: House, map: Map, compass: Compass, camera: Camera, picture: Image, book: BookOpen, pencil: Pencil, trash: Trash, plus: Plus, check: Check, settings: Settings, shield: Shield, lock: Lock, eye: Eye, download: Download,
  upload: Upload, refresh: RefreshCw, search: Search, chart: ChartColumn, bolt: Zap, game: Gamepad2, puzzle: Puzzle,
};

/** One of Mint's own line icons, by the name a plugin uses for it. */
export function FeatureGlyph({ icon, className = "size-5" }: { icon: FeatureIcon; className?: string }) {
  const Icon = ICONS[icon];
  return <Icon className={className} aria-hidden />;
}

import { Sparkles } from "lucide-react";
import { useState } from "react";
import { useToast } from "@/components/ui/toast";
import { createBlend, BlendError } from "./blend-api";
import { blendPath, matchTone, type BlendMember } from "./blend-state";
import { avatarHue, initialOf } from "./jam-state";
import { navigate } from "./navigation";
import { Avatar, avatarSizes, type AvatarSize } from "./people";

const tint = (userId: string, light = 34) => `hsl(${avatarHue(userId)} 42% ${light}%)`;

export function BlendAvatars({ members, size = "md", max = 4, ring }: { members: readonly BlendMember[]; size?: AvatarSize; max?: number; ring?: string }) {
  const shown = members.slice(0, max);
  return <span aria-hidden className="flex -space-x-2">
    {shown.map((member) => <Avatar key={member.userId} {...member} size={size} ring={ring} />)}
    {members.length > max && <span className={`inline-grid shrink-0 place-items-center rounded-full bg-hover font-semibold ring-2 ${ring ?? "ring-elevated"} ${avatarSizes[size]}`}>+{members.length - max}</span>}
  </span>;
}

/** The two-avatar Blend cover: a gradient between the first two members' colours with their initials overlapping. */
export function BlendCover({ members, className = "" }: { members: readonly BlendMember[]; className?: string }) {
  const [a, b] = [members[0], members[1]];
  return <span aria-hidden className={`relative grid shrink-0 place-items-center overflow-hidden ${className}`}
    style={{ background: `linear-gradient(135deg, ${tint(a?.userId ?? "a", 38)}, ${tint(b?.userId ?? a?.userId ?? "b", 26)})` }}>
    <span className="flex -space-x-[18%]" style={{ fontSize: "min(1.5rem, 38%)" }}>
      {[a, b].map((member, index) => member
        ? <span key={member.userId} className="grid aspect-square w-[2.4em] place-items-center rounded-full bg-black/30 font-bold text-white ring-2 ring-white/60 backdrop-blur-[2px]">{initialOf(member.name)}</span>
        : <span key={index} className="grid aspect-square w-[2.4em] place-items-center rounded-full border-2 border-dashed border-white/60 text-white/80"><Sparkles className="size-[1.1em]" /></span>)}
    </span>
  </span>;
}

const toneColour = { high: "text-mint", mid: "text-warn", low: "text-muted", none: "text-muted" } as const;

/** Circular taste-match meter. */
export function MatchRing({ percent, className = "size-28" }: { percent: number | null | undefined; className?: string }) {
  const known = typeof percent === "number";
  const radius = 44, circumference = 2 * Math.PI * radius;
  return <div className={`relative grid shrink-0 place-items-center ${className}`} role="img" aria-label={known ? `${Math.round(percent)} percent taste match` : "Taste match not available yet"}>
    <svg viewBox="0 0 100 100" aria-hidden className={`absolute inset-0 -rotate-90 ${toneColour[matchTone(percent)]}`}>
      <circle cx="50" cy="50" r={radius} fill="none" stroke="currentColor" strokeOpacity=".18" strokeWidth="7" />
      {known && <circle cx="50" cy="50" r={radius} fill="none" stroke="currentColor" strokeWidth="7" strokeLinecap="round"
        strokeDasharray={circumference} strokeDashoffset={circumference * (1 - Math.min(100, Math.max(0, percent)) / 100)}
        className="transition-[stroke-dashoffset] duration-700 motion-reduce:transition-none" />}
    </svg>
    <span aria-hidden className="text-2xl font-extrabold tabular-nums">{known ? <>{Math.round(percent)}<span className="text-base">%</span></> : "–"}</span>
  </div>;
}

/** Starts (or resumes the pending) Blend and opens its invite screen. */
export function useCreateBlend() {
  const { showToast } = useToast();
  const [busy, setBusy] = useState(false);
  const create = async () => {
    if (busy) return;
    setBusy(true);
    try { const blend = await createBlend(); navigate(blendPath(blend.id)); }
    catch (failure) { showToast(failure instanceof BlendError ? failure.message : "Your Blend couldn’t be created. Try again.", "error"); }
    finally { setBusy(false); }
  };
  return { create, busy };
}

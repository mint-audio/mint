"use client";

import { useEffect, useRef, useState } from "react";
import { jamBridge, useJamBadge } from "@/lib/jam-bridge";

/** Under the cover while others are in the Jam: five emoji, which float up over the cover on everyone's screen. */
export function JamReactions({ open }: { open: boolean }) {
  const { reactions } = useJamBadge();
  const [floating, setFloating] = useState<{ key: number; emoji: string; left: number }[]>([]);
  const count = useRef(0);
  useEffect(() => {
    if (!open) return;
    const stop = jamBridge.onReaction((emoji) => {
      if (document.hidden) return;
      setFloating((shown) => [...shown.slice(-23), { key: count.current++, emoji, left: 8 + Math.random() * 78 }]);
    });
    return () => { stop(); setFloating([]); };
  }, [open]);
  if (!reactions.length) return null;
  return <div className="relative z-10 mt-4">
    <div aria-hidden className="pointer-events-none absolute inset-x-0 bottom-full">
      {floating.map(({ key, emoji, left }) => <span key={key} className="jam-float" style={{ left: `${left}%` }}
        onAnimationEnd={() => setFloating((shown) => shown.filter((one) => one.key !== key))}>{emoji}</span>)}
    </div>
    <div role="group" aria-label="React to this song" className="flex justify-center gap-2">
      {reactions.map((emoji) => <button key={emoji} type="button" aria-label={`React with ${emoji}`} onClick={() => jamBridge.react(emoji)}
        className="grid size-11 place-items-center rounded-full text-2xl transition-transform hover:scale-110 hover:bg-hover active:scale-90 motion-reduce:transform-none">{emoji}</button>)}
    </div>
  </div>;
}

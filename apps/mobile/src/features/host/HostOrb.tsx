import React, { useEffect, useRef, useState } from "react";
import Svg, { Path } from "react-native-svg";

export const GREEN = "#1be58a";

export type Orb = "idle" | "thinking" | "speaking";

/** Wobbling ring path: the same three-sine wobble the web orb draws on canvas. */
export function ringPath(cx: number, cy: number, r: number, t: number, phase: number, amp: number, speed: number, gap: number, rot: number) {
  const points = 64, span = Math.PI * 2 - gap;
  let d = "";
  for (let i = 0; i <= points; i++) {
    const a = rot + (i / points) * span;
    const wobble = amp * (Math.sin(a * 3 + t * speed + phase) + .6 * Math.sin(a * 5 - t * speed * 1.3 + phase * 2) + .35 * Math.sin(a * 2 + t * speed * .7));
    const x = cx + Math.cos(a) * r * (1 + wobble), y = cy + Math.sin(a) * r * (1 + wobble);
    d += `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`;
  }
  return gap ? d : `${d}Z`;
}

/** Idle breathes, thinking spins a gap around the ring, speaking pulses. `still` draws it once, for when nobody sees it move. */
export function HostOrb({ state, size, still }: { state: Orb; size: number; still?: boolean }) {
  const [t, setT] = useState(0);
  const motion = useRef({ amp: .045, speed: .7, spin: 0 });
  useEffect(() => {
    if (still) return;
    let frame = 0, drawn = 0;
    // It moves slowly, and redrawing it for every frame kept the phone busy.
    const tick = (now: number) => { if (now - drawn > 30) { drawn = now; setT(now / 1000); } frame = requestAnimationFrame(tick); };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [still]);
  const m = motion.current;
  const target = { idle: { amp: .045, speed: .7 }, thinking: { amp: .03, speed: 1.2 }, speaking: { amp: .13, speed: 2.6 } }[state];
  m.amp += (target.amp - m.amp) * .12;
  m.speed += (target.speed - m.speed) * .12;
  if (state === "thinking") m.spin += .12;
  const pulse = state === "speaking" ? 1 + Math.sin(t * 7) * .02 + Math.sin(t * 3.1) * .015 : 1;
  const r = size * .3 * pulse, width = size * .115, c = size / 2, gap = state === "thinking" ? Math.PI * .5 : 0;
  const back = ringPath(c + r * .1, c + r * .08, r * .98, t, 2.2, m.amp, m.speed, gap, m.spin * .8);
  const front = ringPath(c, c, r, t, 0, m.amp, m.speed, gap, m.spin);
  const stroke = { fill: "none", strokeLinecap: "round" as const, strokeLinejoin: "round" as const };
  return <Svg width={size} height={size} accessibilityElementsHidden importantForAccessibility="no-hide-descendants">
    <Path d={back} stroke="rgba(46,166,214,0.55)" strokeWidth={width * .95} {...stroke} />
    <Path d={front} stroke={GREEN} strokeOpacity={0.07} strokeWidth={width + 30} {...stroke} />
    <Path d={front} stroke={GREEN} strokeOpacity={0.14} strokeWidth={width + 14} {...stroke} />
    <Path d={front} stroke={GREEN} strokeWidth={width} {...stroke} />
  </Svg>;
}

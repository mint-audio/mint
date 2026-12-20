import { toQR } from "toqr";
import { qrPath } from "@mint/client/qr";

/** Encoded in the browser, so invite links never leave it. */
export function JamQr({ text, label, className }: { text: string; label: string; className?: string }) {
  const { box, path } = qrPath(toQR(text));
  return <svg role="img" aria-label={label} viewBox={`0 0 ${box} ${box}`} shapeRendering="crispEdges" className={className}>
    <rect width={box} height={box} fill="#fff" rx="1.5" />
    <path d={path} fill="#04140d" />
  </svg>;
}

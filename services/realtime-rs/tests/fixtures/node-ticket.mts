import { createHmac, timingSafeEqual } from "node:crypto";

function safeEqual(a: string, b: string): boolean {
  const ab = Buffer.from(a);
  const bb = Buffer.from(b);
  return ab.length === bb.length && timingSafeEqual(ab, bb);
}

function signingKey(): string {
  const k = process.env.MINT_SIGNING_SECRET;
  if (!k || k.length < 32) throw new Error("MINT_SIGNING_SECRET must be set (at least 32 characters)");
  return k;
}

export function signToken<T extends object>(purpose: string, payload: T, ttlMs: number): string {
  const body = Buffer.from(JSON.stringify({ ...payload, p: purpose, exp: Date.now() + ttlMs })).toString("base64url");
  const sig = createHmac("sha256", signingKey()).update(body).digest("base64url");
  return `${body}.${sig}`;
}

export function verifyToken<T extends object>(purpose: string, token: string | null | undefined): T | null {
  if (!token) return null;
  const [body, sig] = token.split(".");
  if (!body || !sig) return null;
  const expected = createHmac("sha256", signingKey()).update(body).digest("base64url");
  if (!safeEqual(sig, expected)) return null;
  try {
    const data = JSON.parse(Buffer.from(body, "base64url").toString("utf8")) as T & { p: string; exp: number };
    if (data.p !== purpose || typeof data.exp !== "number" || data.exp < Date.now()) return null;
    return data;
  } catch {
    return null;
  }
}


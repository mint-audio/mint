import { createContext, useContext, useMemo, useState, type ReactNode } from "react";
import { readLook, usualLook, type Look } from "@mint/client/look";
import type { Client } from "../types";

const LookContext = createContext<{ look: Look; change(look: Partial<Look>): void }>({ look: usualLook, change() {} });

export function LookProvider({ client, children }: { client: Client; children: ReactNode }) {
  const [look, setLook] = useState(() => readLook(client.read("look")));
  const value = useMemo(() => ({ look, change(next: Partial<Look>) {
    const all = { ...look, ...next };
    client.write("look", all);
    setLook(all);
  } }), [client, look]);
  return <LookContext.Provider value={value}>{children}</LookContext.Provider>;
}

/** What this phone's owner chose under Settings → Look. */
export const useLook = () => useContext(LookContext);

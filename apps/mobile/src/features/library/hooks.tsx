import { s } from "./styles";
import { keep, savedAnswer } from "../../hooks/useRequest";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { useFocusEffect } from "@react-navigation/native";
import { Alert, View } from "react-native";
import { Text } from "../../ui/text";
import type { Client, ScreenProps } from "../../types";
import { Button } from "../../ui/primitives";


export const message = (error: unknown) => error instanceof Error ? error.message : "Couldn't load your music.";

export function confirm(title: string, description: string, action: string, onPress: () => void) {
  Alert.alert(title, description, [{ text: "Cancel", style: "cancel" }, { text: action, style: "destructive", onPress }]);
}

export function useResource<T>(client: Client, path: string, revision: number) {
  const [data, setData] = useState(() => savedAnswer<T>(client, path));
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  useEffect(() => {
    if (!path) return;
    let current = true;
    setLoading(true);
    setError("");
    client.request<T>(path).then(result => { if (current) setData(keep(result)); })
      .catch(reason => { if (current) setError(message(reason)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [client, path, revision]);
  return { data, error, loading };
}

export function useChanges({ client, notify }: ScreenProps) {
  const [revision, setRevision] = useState(0);
  const [busy, setBusy] = useState(false);
  const refresh = useCallback(() => setRevision(v => v + 1), []);
  const opened = useRef(false);
  useFocusEffect(useCallback(() => {
    if (opened.current) refresh();
    opened.current = true;
  }, [refresh]));
  async function change(path: string | string[], method: string, body?: object, done?: (result: { id: string }) => void) {
    if (busy) return;
    setBusy(true);
    const [first, ...rest] = [path].flat();
    let changed = false;
    try {
      const result = await client.request<{ id: string }>(first, method, body);
      changed = true;
      for (const next of rest) await client.request(next, method, body);
      done?.(result);
    } catch (e) { notify(message(e)); }
    if (changed) refresh();
    setBusy(false);
  }
  return { refresh, revision, busy, change };
}

export function Failure({ error, retry }: { error: string; retry(): void }) {
  return error ? <View style={s.panel}>
    <Text style={s.error} accessibilityRole="alert">{error}</Text>
    <Button label="Try again" onPress={retry} />
  </View> : null;
}

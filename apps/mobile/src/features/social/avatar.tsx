import React, { createContext, useContext, useSyncExternalStore } from "react";
import { StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import { Image } from "expo-image";
import { photoPath, type PeopleStore, type Person } from "@mint/client/people";
import { avatarHue, initialOf } from "../../../../web/src/browser/jam-state";
import type { Client } from "../../types";

export const PeopleContext = createContext<{ store: PeopleStore; client: Client } | null>(null);
const nothing = () => () => {};

export function usePeople() {
  const store = useContext(PeopleContext)?.store;
  return useSyncExternalStore(store?.subscribe ?? nothing, () => store?.get() ?? null);
}

/** A member's face everywhere in Mint: their photo, or the first letter of their name. */
export function Avatar({ person, size = 40, style }: { person: Person; size?: number; style?: object }) {
  const client = useContext(PeopleContext)?.client, photo = photoPath(usePeople(), person.userId);
  return <View style={[{ width: size, height: size, borderRadius: size / 2, alignItems: "center", justifyContent: "center", overflow: "hidden",
    backgroundColor: `hsl(${avatarHue(person.userId)}, 42%, 34%)` }, style]}>
    <Text style={{ color: "#fff", fontWeight: "800", fontSize: size * 0.4 }}>{initialOf(person.name)}</Text>
    {client && photo && <Image source={client.url(photo)} recyclingKey={photo} cachePolicy="memory-disk" pointerEvents="none" style={StyleSheet.absoluteFill} />}
  </View>;
}

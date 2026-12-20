import { useResource } from "./DevicesScreen";
import { Row, Page, useAction } from "../features/settings/ui";
import { s } from "../features/settings/styles";
import { useEffect, useState } from "react";
import { ActivityIndicator, Alert, View } from "react-native";
import { Text, TextInput } from "../ui/text";
import * as DocumentPicker from "expo-document-picker";
import { File, Paths } from "expo-file-system";
import { fetch as expoFetch } from "expo/fetch";
import { openBrowserAsync } from "expo-web-browser";
import { pastedImport, readMusicFiles, type FileImport } from "@mint/client/song-list";
import { bringText, importServices, type ImportService } from "@mint/client/spotify-import";
import { plural } from "@mint/client/library";
import { importHeadline, sourceKindLabel } from "../../../web/src/lib/spotify-import-model";
import type { Client, ScreenProps } from "../types";
import { Button } from "../ui/primitives";
import { Sheet, useSheet } from "../ui/sheets";
import { SongSearch } from "./CollectionScreen";
import { colors } from "../ui/theme";

export const imports = "/api/spotify-import";

type Headline = Parameters<typeof importHeadline>[0];

export type Summary = {
  id: string; createdAt: string; status: Headline["status"]; provider?: Headline["provider"]; service?: string | null; error?: string;
  counts: { pending: number; imported: number; failed: number };
};

/** A song nobody is named for can't be matched, only found by hand. */
const retryable = (item: Failed) => item.canRetry && item.artists.length > 0;

export type Failed = { id: string; title: string; artists: string[]; reason?: string; canRetry: boolean; canAttachSource: boolean };

export type Detail = Summary & {
  sources: { id: string; title: string; kind: string; total: number; selected: boolean; state: string; error?: string; owner?: string }[];
  failed: Failed[];
  /** Missing on servers that can't take a song found by hand. */
  lists?: boolean;
};

/** Servers before imports from other services don't say where one came from. */
const headline = (item: Summary) => importHeadline({ ...item, provider: item.provider ?? "spotify" });

export function Imports(props: ScreenProps) {
  const [id, setId] = useState<string>();
  return id ? <ImportDetail {...props} id={id} close={() => setId(undefined)} /> :
    <ImportList {...props} open={setId} />;
}

export function ImportList({ client, offline, notify, open }: ScreenProps & { open(id: string): void }) {
  const { busy, run } = useAction(notify);
  const { data, status } = useResource<{ configured: boolean; lists?: boolean; providers?: { spotify: boolean }; services?: ImportService[]; imports: Summary[] }>(client, imports, offline, true);
  const services = importServices(data), accounts = services.filter(service => service.account);
  return <Page>
    {data?.lists && <BringMusic services={services} client={client} disabled={offline || busy} busy={busy} run={run} open={open} />}
    {data && !data.lists && !accounts.length && <Text style={s.note}>Imports aren’t available on this server.</Text>}
    {accounts.map(({ id, name }) => <View key={id} style={s.card}>
      <Text style={s.title}>Your whole {name} library</Text>
      <Text style={s.note}>Sign in once to bring over your liked songs, albums and playlists.</Text>
      <Button label={busy ? "One moment…" : `Connect ${name}`} primary={!data?.lists} disabled={offline || busy}
        onPress={() => run(async () => {
          const result = await client.request<{ url: string; importId: string }>(`${imports}/start`, "POST", { service: id });
          // The server only hands out addresses of the service its plugin names.
          const url = new URL(result.url);
          if (url.protocol !== "https:" || url.username || url.password) throw new Error(`${name} sent an address that isn’t safe to open.`);
          await openBrowserAsync(url.href);
          open(result.importId);
        })} />
    </View>)}
    <Text style={s.title}>Recent imports</Text>
    {status}
    {data?.imports.length === 0 && <Text style={s.note}>No imports yet.</Text>}
    {data?.imports.map(item => <Row key={item.id} title={new Date(item.createdAt).toLocaleDateString()}
      detail={headline(item)} onPress={() => open(item.id)} />)}
  </Page>;
}

/** Links, pasted songs and files: everything goes in one box and starts right away. */
function BringMusic({ services, client, disabled, busy, run, open }: {
  services: ImportService[]; client: Client; disabled: boolean; busy: boolean; run(action: () => Promise<void>): void; open(id: string): void;
}) {
  const [text, setText] = useState("");
  const { label, text: about, placeholder } = bringText(services);
  async function bring(what: { link: string } | FileImport) {
    if ("playlists" in what && !what.playlists.length && !what.history) throw new Error("No songs were found. Put one on each line, like Artist - Title.");
    open((await client.request<Detail>(`${imports}/list`, "POST", what)).id);
  }
  return <View style={s.card}>
    <Text style={s.title}>Bring your music</Text>
    <Text style={s.note}>{about}</Text>
    <TextInput accessibilityLabel={label} placeholder={placeholder} multiline
      style={[s.input, s.message]} value={text} onChangeText={setText} autoCapitalize="none" autoCorrect={false} placeholderTextColor={colors.muted} />
    <View style={s.controls}>
      <Button label={busy ? "One moment…" : "Bring it over"} primary disabled={disabled || !text.trim()} onPress={() => run(() => bring(pastedImport(text)))} />
      <Button label="Choose files" disabled={disabled} onPress={() => run(async () => {
        const picked = await DocumentPicker.getDocumentAsync({ type: "*/*", multiple: true, copyToCacheDirectory: true });
        if (picked.canceled) return;
        const files = picked.assets.map(asset => ({ name: asset.name, file: new File(asset.uri) }));
        try {
          await bring(await readMusicFiles(files.map(({ name, file }) => ({ name, bytes: async () => {
            if (file.size > 20_000_000) throw new Error(`${name} is too big to be a song list.`);
            return file.bytes();
          } }))));
        } finally {
          for (const { file } of files) if (file.uri.startsWith(Paths.cache.uri) && file.exists) file.delete();
        }
      })} />
    </View>
  </View>;
}

export function ImportDetail({ id, client, player, offline, notify, close }: ScreenProps & { id: string; close(): void }) {
  const [limit, setLimit] = useState(25);
  const [show, setShow] = useState(40);
  const [search, setSearch] = useState("");
  const [poll, setPoll] = useState(true);
  const { busy, run } = useAction(notify);
  const path = `${imports}/${id}`;
  const { data, setData, refresh, status } = useResource<Detail>(client, `${path}?failedLimit=${limit}`, offline, poll);
  useEffect(() => {
    if (data) setPoll(["authorizing", "scanning", "running"].includes(data.status));
  }, [data?.status]);
  const disabled = offline || busy;
  const ready = data?.status === "ready";
  const sources = data?.sources.filter(source => ready
    ? `${source.title} ${source.kind} ${source.owner || ""}`.toLowerCase().includes(search.trim().toLowerCase())
    : source.error || !["ready", "fetched"].includes(source.state)) ?? [];
  const available = sources.filter(source => source.state !== "empty");
  const all = available.every(source => source.selected);
  const chosen = data?.sources.filter(source => source.selected && source.state !== "empty").length || 0;
  const mutate = (action: () => Promise<unknown>) => run(async () => { await action(); refresh(); });
  const select = (sourceIds: string[], selected: boolean) => run(async () => {
    setData(await client.request<Detail>(path, "PATCH", { sourceIds, selected }));
  });
  return <Page>
    <View style={s.controls}><Button label="All imports" onPress={close} disabled={busy} /></View>
    {status}
    {data && <>
      <View style={s.card}>
        <Text style={s.title}>{headline(data)}</Text>
        {data.error ? <Text style={data.status === "failed" ? s.error : s.note}>{data.error}</Text> : null}
        {data.status === "authorizing" && <Text style={s.note}>Finish in the browser, then return here. If you declined or the link expired, cancel and connect again.</Text>}
        {data.status === "running" && <Text style={s.note}>Mint will keep importing if you leave this screen.</Text>}
        {ready && <Button label={`Import selected (${chosen})`} primary disabled={!chosen || disabled} onPress={() =>
          Alert.alert("Import selected music?", "Mint will copy your selection and try to find missing recordings.", [
            { text: "Back", style: "cancel" },
            { text: "Import", onPress: () => run(async () => {
              setData(await client.request<Detail>(`${path}/confirm`, "POST", {}));
            }) },
          ])} />}
        {["authorizing", "scanning", "ready"].includes(data.status) && <Button label="Cancel import" disabled={disabled}
          onPress={() => Alert.alert("Cancel this import?", "Your selections will be lost.", [
            { text: "Keep", style: "cancel" },
            { text: "Cancel import", style: "destructive", onPress: () => run(async () => {
              await client.request(`${path}/cancel`, "POST", {}); close();
            }) },
          ])} />}
        {busy && <ActivityIndicator color={colors.mint} />}
      </View>
      {ready && <>
        <TextInput style={s.input} accessibilityLabel="Find a playlist, album or liked songs" placeholder="Find a playlist, album or liked songs"
          placeholderTextColor={colors.muted} value={search} onChangeText={value => { setSearch(value); setShow(40); }} />
        {available.length > 0 && <Button label={`${all ? "Clear" : "Select"} ${search.trim() ? "matches" : "all"} (${available.length})`}
          disabled={disabled} onPress={() => select(available.map(item => item.id), !all)} />}
        {!sources.length && <Text style={s.note}>No matches.</Text>}
      </>}
      {sources.slice(0, show).map(item => <Row key={item.id} title={item.title}
        detail={[sourceKindLabel(item.kind as Parameters<typeof sourceKindLabel>[0]), item.owner, plural(item.total, "song"),
          item.error || (item.state === "empty" ? "Nothing to import" : item.state === "pending" ? "Reading…" : !ready && "Couldn’t be read")].filter(Boolean).join(" · ")}
        disabled={disabled || !ready || item.state === "empty"} checked={item.selected} onPress={() => select([item.id], !item.selected)} />)}
      {sources.length > show && <Button label="Show more" onPress={() => setShow(show + 40)} />}
      {!!data.failed.length && <View style={s.row}>
        <Text style={[s.title, s.grow]}>Couldn’t find these</Text>
        {data.lists && data.failed.some(retryable) && <Button label="Try all again" disabled={disabled} onPress={() => mutate(() => client.request(`${path}/retry`, "POST", {}))} />}
      </View>}
      {data.failed.map(item => <FailedItem key={item.id} client={client} player={player} item={item} find={!!data.lists} disabled={disabled} mutate={mutate} saved={refresh} />)}
      {data.failed.length < data.counts.failed && limit < 3000 && <Button label="Show more" onPress={() => setLimit(limit + 25)} />}
    </>}
  </Page>;
}

export async function upload(client: Client, path: string) {
  const result = await DocumentPicker.getDocumentAsync({ type: "audio/*", copyToCacheDirectory: true });
  if (result.canceled) return;
  const asset = result.assets[0];
  const file = new File(asset.uri);
  try {
    const grant = await client.request<{ url: string; token: string; maxBytes: number }>(path, "POST", {});
    if (file.size > grant.maxBytes) throw new Error("The audio file exceeds this server’s upload limit.");
    const url = new URL(grant.url);
    if (url.username || url.password || (url.protocol !== "https:" &&
      !(url.protocol === "http:" && ["localhost", "127.0.0.1"].includes(url.hostname)))) throw new Error("A secure upload address is required.");
    const response = await expoFetch(url.href, {
      method: "PUT", body: (asset as { file?: Blob }).file ?? file, redirect: "error", credentials: "omit",
      headers: { Authorization: `Bearer ${grant.token}`, "Content-Type": asset.mimeType || "application/octet-stream" },
    });
    if (!response.ok) throw new Error(`Upload failed (${response.status}). Try again.`);
  } finally {
    if (file.uri.startsWith(Paths.cache.uri) && file.exists) file.delete();
  }
}

export function FailedItem({ client, player, item, find, disabled, mutate, saved }: {
  client: Client; player: ScreenProps["player"]; item: Failed; find: boolean; disabled: boolean; mutate(action: () => Promise<unknown>): void; saved(): void;
}) {
  const sheet = useSheet();
  const path = `${imports}/items/${item.id}`;
  return <View style={s.card}>
    <Text style={s.name}>{item.title}</Text>
    <Text style={s.note}>{[item.artists.join(", "), item.reason || "Not imported"].filter(Boolean).join(" · ")}</Text>
    <View style={s.controls}>
      {find && item.canAttachSource && <Button label="Find it" primary disabled={disabled} onPress={() => sheet(close =>
        <Sheet title={`Find “${item.title}”`} tall scroll={false} close={close}>
          <SongSearch client={client} offline={disabled} player={player} initial={[item.artists[0], item.title].filter(Boolean).join(" ")}
            add={async trackId => { await client.request(`${path}/source`, "POST", { trackId }); close(); saved(); }} />
        </Sheet>)} />}
      {retryable(item) && <Button label="Try again" disabled={disabled} onPress={() => mutate(() => client.request(`${path}/retry`, "POST", {}))} />}
      {item.canAttachSource && <Button label="Upload a file" disabled={disabled} onPress={() => mutate(() => upload(client, `${path}/upload`))} />}
    </View>
  </View>;
}

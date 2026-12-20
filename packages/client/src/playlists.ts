/** Sharing a playlist with a link, and keeping a queue as a playlist, for both apps. */
export type PlaylistRole = "owner" | "editor" | "viewer";
export type LinkAccess = "off" | "listen" | "edit";
/** The link of a playlist its owner shares; null while off, missing from an older server or a smart playlist. */
export type PlaylistShare = { code: string; canEdit: boolean } | null;

export const canEditPlaylist = (playlist: { role: PlaylistRole }) => playlist.role !== "viewer";
export const linkAccess = (share: PlaylistShare): LinkAccess => !share ? "off" : share.canEdit ? "edit" : "listen";
export const accessChoices: { id: LinkAccess; label: string; hint: string }[] = [
  { id: "off", label: "Off", hint: "Only people you add can open this playlist." },
  { id: "listen", label: "Can listen", hint: "Anyone on this Mint with the link can listen." },
  { id: "edit", label: "Can edit", hint: "Anyone on this Mint with the link can add and change songs." },
];
/** What someone on a playlist may do. An older server only has people who can edit. */
export const memberAccess = (person: { accepted?: boolean; canEdit?: boolean }) =>
  person.accepted === false ? "Invited" : person.canEdit === false ? "Can listen" : "Can edit";
export const roleLabel = (role: PlaylistRole) => role === "owner" ? "Playlist" : role === "editor" ? "Collaborative playlist" : "Shared playlist";

export const playlistJoinPath = (code: string) => `/app/playlist/${encodeURIComponent(code)}`;
/** The code in a pasted link, or a code on its own. */
export function playlistCode(text: string) {
  const code = /\/app\/playlist\/([a-z0-9]+)/i.exec(text)?.[1] ?? text.trim();
  return /^[a-z0-9]{12}$/i.test(code) ? code.toUpperCase() : null;
}

/** `path` is below /api/music. */
type Send = <T>(path: string, method: string, body: object) => Promise<T>;
const most = 1000;
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

export const queueTitle = (name = "My queue", now = new Date()) =>
  `${name} · ${now.toLocaleDateString(undefined, { day: "numeric", month: "short" })}`;

/** Makes a playlist of these songs in this order. Songs that are not in Mint, or gone from it, are left out. */
export async function saveAsPlaylist(send: Send, title: string, trackIds: readonly string[]) {
  const ids = trackIds.filter((id) => uuid.test(id));
  if (!ids.length) throw new Error("These songs aren’t in Mint yet.");
  // Asking to skip songs only when needed keeps this working with an older server.
  const add = <T>(path: string, method: string, body: object) => send<T>(path, method, body).catch((error: unknown) => {
    if (!(error instanceof Error) || !/no longer exist/i.test(error.message)) throw error;
    return send<T>(path, method, { ...body, skipMissing: true });
  });
  const { id, revision: first } = await add<{ id: string; revision: number }>("collections", "POST", { title, trackIds: ids.slice(0, most) });
  const path = `collections/${id}`;
  let revision = first;
  try {
    for (let start = most; start < ids.length; start += most) {
      ({ revision } = await add<{ revision: number }>(path, "PATCH", { action: "append", revision, trackIds: ids.slice(start, start + most) }));
    }
  } catch (error) {
    // Half a queue is worse than trying again.
    await send(path, "PATCH", { action: "delete", revision }).catch(() => undefined);
    throw error;
  }
  return { id, title };
}

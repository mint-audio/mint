// The one menu of a playlist, for both apps: what it offers, in which order and in which words. An app says what it can
// do where the menu opens, and shows what comes back. A page of a playlist has only Play, Shuffle and this.
import { canEditPlaylist, type PlaylistRole } from "./playlists";
import { canShow, showLabel } from "./profiles";
import { playlistBlockLabel } from "./taste";

const order = ["play", "shuffle", "save", "enhance", "plugin", "add", "addTo", "order", "edit", "rules", "covers", "download", "share", "visibility", "pin", "folder", "copy", "keepOut", "leave", "delete"] as const;
export type PlaylistAct = (typeof order)[number];
/** What is known of the playlist. Leaving something out hides what depends on it, as an older server does. */
export type PlaylistAbout = {
  /** Liked Songs: nobody's to change, share or delete. */ liked?: boolean; role?: PlaylistRole; rules?: unknown; onProfile?: boolean; saved?: boolean; pinned?: boolean;
  artworkUrl?: string | null; enhanced?: boolean; keptOut?: boolean;
};
export type PlaylistRow<O> = { key: string; act: PlaylistAct; label: string; danger?: boolean; /** What a plugin adds. */ opening?: O };

const labels: Record<Exclude<PlaylistAct, "plugin">, (about: PlaylistAbout) => string> = {
  play: () => "Play", shuffle: () => "Shuffle", save: () => "Save to Your Library", enhance: ({ enhanced }) => enhanced ? "Turn off Enhance" : "Enhance",
  add: () => "Add songs", addTo: ({ liked }) => liked ? "Add to a playlist" : "Add to another playlist", order: () => "Reorder songs", edit: () => "Edit details", rules: () => "Choose what goes in",
  covers: () => "Use album covers", download: () => "Download", share: ({ role }) => role === "owner" ? "Share" : "People", visibility: ({ onProfile }) => showLabel(!!onProfile),
  pin: ({ pinned }) => pinned ? "Unpin" : "Pin to top", folder: () => "Move to folder", copy: () => "Make a copy", keepOut: ({ keptOut }) => playlistBlockLabel(!!keptOut),
  leave: () => "Leave playlist", delete: () => "Delete playlist",
};

function fits(act: PlaylistAct, about: PlaylistAbout) {
  if (act === "play" || act === "shuffle" || act === "plugin" || act === "addTo" || act === "download") return true;
  if (about.liked || !about.role) return false;
  const smart = !!about.rules, mine = about.saved !== false, role = about.role, edits = canEditPlaylist({ role });
  switch (act) {
    case "save": return !mine;
    case "enhance": case "copy": case "keepOut": return !smart;
    case "add": case "order": return edits && !smart;
    case "edit": return edits;
    case "rules": return edits && smart;
    case "covers": return edits && !!about.artworkUrl;
    case "share": return mine && !smart;
    case "visibility": return canShow({ ...about, role, rules: about.rules });
    case "pin": case "folder": return mine && about.pinned !== undefined;
    case "leave": return mine && role !== "owner";
    case "delete": return role === "owner";
  }
}

/** `can` names what the app can do here; `openings` are what plugins do with a playlist. */
export function playlistMenu<O extends { key: string; label: string }>(about: PlaylistAbout, can: Partial<Record<PlaylistAct, unknown>>, openings: readonly O[] = []): PlaylistRow<O>[] {
  return order.flatMap((act): PlaylistRow<O>[] => {
    if (act === "plugin") return openings.map((opening) => ({ key: opening.key, act, label: opening.label, opening }));
    if (!can[act] || !fits(act, about)) return [];
    return [{ key: act, act, label: labels[act](about), ...(act === "leave" || act === "delete" ? { danger: true } : {}) }];
  });
}

export const SAVED = "Saved to Your Library";
export const removeQuestion = (title: string, owner: boolean) => owner
  ? { title: `Delete ${title}?`, text: "This removes the playlist for you and everyone you shared it with. Songs stay in your library.", action: "Delete" }
  : { title: `Leave ${title}?`, text: "This playlist leaves your library.", action: "Leave" };

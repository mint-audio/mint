// The page of this app a Mint link leads to.
import { currentFeatures } from "@mint/client/features";
import type { LinkTarget } from "@mint/client/links";
import type { Route } from "../types";

export function linkRoute({ kind, id, song, page, item }: LinkTarget): Route {
  if (kind === "jam" || kind === "blendInvite") return { kind: "social", id: kind, code: id, title: "Jams & Blends" };
  if (kind === "plugin") return { kind, id, page, item, title: currentFeatures().find(feature => feature.id === id)?.name };
  if (kind === "member") return { kind, id, page, title: page === "followers" ? "Followers" : page ? "Following" : "Profile" };
  return { kind, id, ...(song ? { song } : {}) };
}

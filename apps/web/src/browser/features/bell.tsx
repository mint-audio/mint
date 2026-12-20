import clsx from "clsx";
import { Bell } from "lucide-react";
import { useEffect, useState } from "react";
import { currentFeatures, FEATURE_NOTICES, FEATURE_SEEN, featuresSeen, readNotices, unseenNotices, type FeatureNews, type FeatureNotice } from "@mint/client/features";
import { TileArt } from "@/components/app/shelf";
import { Dialog } from "@/components/ui/interactive";
import { navigate } from "../navigation";
import { ago } from "../server-health";
import { featureRequest, useFeatures } from "./api";
import { FeatureGlyph } from "./icons";
import { useFeatureData } from "./load";
import { pageHref } from "./surface";

/** Where a message leads: its page, or the feature's first one. */
export function noticeHref({ feature: id, page, item }: Pick<FeatureNotice, "feature" | "page" | "item">): string | undefined {
  const feature = currentFeatures().find((one) => one.id === id), at = page ?? feature?.pages.find(({ menu, admin }) => menu && !admin)?.id;
  return feature && at ? pageHref(feature, at, page ? item : undefined) : undefined;
}
/** A message as it comes in. */
export function noticeToast(news: FeatureNews, showToast: (message: string, tone?: "neutral", action?: { label: string; onAction: () => void }) => void) {
  if (!("notice" in news)) return;
  const { notice } = news, href = noticeHref(notice);
  showToast([notice.title, notice.text].filter(Boolean).join(" · "), "neutral", href ? { label: "Open", onAction: () => navigate(href) } : undefined);
}

function Messages({ close }: { close: () => void }) {
  const features = useFeatures(), { data, error, reload } = useFeatureData({ path: FEATURE_NOTICES, key: "notices", place: "notices", read: readNotices });
  useEffect(() => { if (data?.some(({ seen }) => !seen)) void featureRequest(FEATURE_SEEN, "POST", { all: true }).then(featuresSeen, () => undefined); else if (data) featuresSeen(); }, [data]);
  if (!data) return <p role="status" className="py-8 text-center text-sm text-muted">{error ? <>{error.message} <button type="button" onClick={reload} className="min-h-11 font-semibold text-fg hover:underline">Try again</button></> : "Loading…"}</p>;
  if (!data.length) return <p className="py-10 text-center text-sm text-muted">No messages yet.</p>;
  return <ul className="-mx-2">{data.map((notice) => {
    const owner = features.find(({ id }) => id === notice.feature), href = noticeHref(notice), when = notice.at ? ago(Date.parse(notice.at)) : "";
    return <li key={notice.id}><button type="button" disabled={!href} onClick={() => { close(); navigate(href!); }} className={clsx("flex min-h-14 w-full items-center gap-3 rounded-control px-2 py-2.5 text-left focus-visible:outline-2 focus-visible:outline-mint", href && "hover:bg-hover")}>
      {notice.picture ? <TileArt imageUrl={notice.picture} className="size-11 rounded-md" /> : <span className="grid size-11 shrink-0 place-items-center"><FeatureGlyph icon={notice.icon ?? owner?.icon ?? "bell"} className="size-5 text-mint" /></span>}
      <span className="min-w-0 flex-1"><span className="block break-words text-sm font-semibold">{notice.title}</span>{notice.text && <span className="block break-words text-sm text-muted">{notice.text}</span>}<span className="block text-xs text-muted">{[owner?.name, when].filter(Boolean).join(" · ")}</span></span>
      {!notice.seen && <span className="size-2 shrink-0 rounded-full bg-mint"><span className="sr-only">New</span></span>}</button></li>;
  })}</ul>;
}

/** In Home's header, and only where something may send messages. */
export function FeatureBell({ className }: { className?: string }) {
  const unseen = unseenNotices(useFeatures()), [open, setOpen] = useState(false);
  if (unseen === undefined) return null;
  return <><button type="button" onClick={() => setOpen(true)} aria-haspopup="dialog" aria-label={unseen ? `Messages (${unseen} new)` : "Messages"} title="Messages" className={clsx("feature-bell z-10 grid size-11 shrink-0 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint", className ?? "relative")}><Bell className="size-5" aria-hidden />
    {unseen > 0 && <span aria-hidden className="absolute right-2 top-2 size-2.5 rounded-full bg-mint" />}</button>
    {open && <Dialog open onOpenChange={setOpen} title="Messages" variant="sheet"><div className="mt-4"><Messages close={() => setOpen(false)} /></div></Dialog>}</>;
}

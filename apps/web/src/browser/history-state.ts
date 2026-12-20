import {
  deleteHistory, fetchHistory, fetchHistoryPreferences, HISTORY_MAX_PAGE, HISTORY_PAGE_SIZE,
  setHistoryPrivateSession, type HistoryEntry,
} from "./history-api";

export type BrowserHistoryState = {
  entries: HistoryEntry[] | null;
  privateSession: boolean | null;
  page: number;
  busy: boolean;
  saving: boolean;
  error: string;
  notice: string;
};

const message = (error: unknown) => error instanceof Error ? error.message : "Listening history is unavailable. Try again.";

export class HistoryState {
  state: BrowserHistoryState = { entries: null, privateSession: null, page: 0, busy: true, saving: false, error: "", notice: "" };
  private sequence = 0;
  private disposed = false;
  private locked = false;

  constructor(
    private readonly publish: (state: BrowserHistoryState) => void,
    private readonly resetPlayerHistory: () => void,
    private readonly fetcher: typeof fetch = fetch,
  ) {}

  private update(patch: Partial<BrowserHistoryState>) {
    if (this.disposed) return;
    this.state = { ...this.state, ...patch };
    this.publish(this.state);
  }

  dispose() {
    this.disposed = true;
    this.sequence++;
  }

  async load(page = this.state.page) {
    if (this.locked || this.disposed || !Number.isInteger(page) || page < 0 || page > HISTORY_MAX_PAGE) return;
    const sequence = ++this.sequence;
    this.update({ entries: null, privateSession: null, page, busy: true, error: "", notice: "" });
    try {
      const [entries, privateSession] = await Promise.all([
        fetchHistory(page, this.fetcher), fetchHistoryPreferences(this.fetcher),
      ]);
      if (sequence !== this.sequence || this.disposed) return;
      this.update({ entries, privateSession, busy: false });
    } catch (error) {
      if (sequence === this.sequence) this.update({ entries: null, privateSession: null, busy: false, error: message(error) });
    }
  }

  async change(change: { kind: "private"; value: boolean } | { kind: "delete"; /** Null for everything. */ eventIds: string[] | null }) {
    if (this.locked || this.disposed || this.state.busy || !this.state.entries || this.state.privateSession === null) return;
    if (change.kind === "delete" && change.eventIds !== null) {
      const shown = new Set(this.state.entries.slice(0, HISTORY_PAGE_SIZE).map((entry) => entry.event.id));
      if (!change.eventIds.length || !change.eventIds.every((id) => shown.has(id))) return;
    }
    this.locked = true;
    const sequence = ++this.sequence;
    const page = change.kind === "delete" && change.eventIds === null ? 0 : this.state.page;
    this.update({ busy: true, saving: true, error: "", notice: "" });
    this.resetPlayerHistory();
    let changeError = "";
    try {
      if (change.kind === "private") await setHistoryPrivateSession(change.value, this.fetcher);
      else for (const id of change.eventIds ?? [null]) await deleteHistory(id, this.fetcher);
    } catch (error) {
      changeError = `${message(error)} The change may have been applied; check the refreshed state before trying again.`;
    } finally {
      this.resetPlayerHistory();
    }
    if (this.disposed || sequence !== this.sequence) { this.locked = false; return; }
    try {
      let [entries, privateSession] = await Promise.all([
        fetchHistory(page, this.fetcher), fetchHistoryPreferences(this.fetcher),
      ]);
      let resolvedPage = page;
      if (page > 0 && !entries.length) {
        entries = await fetchHistory(0, this.fetcher);
        resolvedPage = 0;
      }
      if (this.disposed || sequence !== this.sequence) return;
      const notice = change.kind === "private"
        ? privateSession !== change.value ? "Private session changed again. Showing the current setting."
          : change.value ? "Private session started. New plays won't be recorded." : "Listening history is recording again."
        : change.eventIds === null ? "Your listening history was deleted." : "Removed from your history.";
      this.update({ entries, privateSession, page: resolvedPage, busy: false, saving: false, error: changeError, notice: changeError ? "" : notice });
    } catch (error) {
      if (sequence === this.sequence) this.update({ entries: null, privateSession: null, page, busy: false, saving: false,
        error: `${changeError || "Change confirmed."} Could not refresh listening history: ${message(error)}` });
    } finally {
      this.locked = false;
    }
  }
}

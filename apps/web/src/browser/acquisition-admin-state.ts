import { fetchAcquisitionJobs, retryAcquisitionJob, retryFailedJobs, type AcquisitionFilter, type AcquisitionJob, type AcquisitionPage } from "./acquisition-admin-api";

export type AcquisitionStateValue = {
  filter: AcquisitionFilter; cursors: (string | null)[]; data: AcquisitionPage | null;
  busy: boolean; saving: boolean; error: string; notice: string;
};
const message = (error: unknown) => error instanceof Error ? error.message : "Jobs are unavailable. Try again.";

export class AcquisitionAdminState {
  state: AcquisitionStateValue = { filter: "all", cursors: [null], data: null, busy: true, saving: false, error: "", notice: "" };
  private sequence = 0;
  private locked = false;
  private disposed = false;
  constructor(private readonly publish: (state: AcquisitionStateValue) => void, private readonly fetcher: typeof fetch = fetch) {}
  private update(patch: Partial<AcquisitionStateValue>) {
    if (this.disposed) return;
    this.state = { ...this.state, ...patch };
    this.publish(this.state);
  }
  dispose() { this.disposed = true; this.sequence++; }
  async load(filter = this.state.filter, cursors = this.state.cursors) {
    if (this.disposed || this.locked) return;
    const sequence = ++this.sequence;
    this.update({ filter, cursors, data: null, busy: true, error: "", notice: "" });
    try {
      const data = await fetchAcquisitionJobs(filter, cursors[cursors.length - 1]!, this.fetcher);
      if (sequence === this.sequence) this.update({ data, busy: false });
    } catch (error) {
      if (sequence === this.sequence) this.update({ data: null, busy: false, error: message(error) });
    }
  }
  async retry(item: AcquisitionJob) {
    if (!this.state.data?.jobs.includes(item)) return;
    await this.save(async () => { await retryAcquisitionJob(item, this.fetcher); return "Acquisition queued for retry."; });
  }
  async retryFailed() {
    await this.save(async () => {
      const queued = await retryFailedJobs(this.fetcher);
      return queued ? `${queued} ${queued === 1 ? "song" : "songs"} queued for retry.` : "Nothing to retry.";
    });
  }
  private async save(action: () => Promise<string>) {
    if (this.disposed || this.locked || this.state.busy) return;
    this.locked = true;
    const sequence = ++this.sequence;
    this.update({ busy: true, saving: true, error: "", notice: "" });
    let error = "", notice = "";
    try { notice = await action(); }
    catch (failure) { error = `${message(failure)} The retry may have been applied; check the refreshed state before trying again.`; }
    try {
      const data = await fetchAcquisitionJobs(this.state.filter, this.state.cursors[this.state.cursors.length - 1]!, this.fetcher);
      if (sequence === this.sequence) this.update({ data, busy: false, saving: false, error, notice });
    } catch (failure) {
      if (sequence === this.sequence) this.update({ data: null, busy: false, saving: false,
        error: `${error || "Retry confirmed."} Could not refresh jobs: ${message(failure)}` });
    } finally { this.locked = false; }
  }
}

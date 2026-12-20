import { changeAnalysis, fetchAnalysisDiagnostics, type AnalysisChange, type AnalysisControls, type AnalysisDiagnostics } from "./analysis-admin-api";

export type AnalysisStateValue = {
  data: AnalysisDiagnostics | null;
  controls: AnalysisControls | null;
  dirty: boolean;
  controlsChanged: boolean;
  busy: boolean;
  saving: boolean;
  error: string;
  notice: string;
};
const message = (error: unknown) => error instanceof Error ? error.message : "Analysis is unavailable. Try again.";

export class AnalysisAdminState {
  state: AnalysisStateValue = { data: null, controls: null, dirty: false, controlsChanged: false, busy: true, saving: false, error: "", notice: "" };
  private sequence = 0;
  private locked = false;
  private loading = false;
  private disposed = false;
  private controlsBaseline: AnalysisControls | null = null;
  constructor(private readonly publish: (state: AnalysisStateValue) => void, private readonly fetcher: typeof fetch = fetch) {}

  private update(patch: Partial<AnalysisStateValue>) {
    if (this.disposed) return;
    this.state = { ...this.state, ...patch };
    this.publish(this.state);
  }
  dispose() { this.disposed = true; this.sequence++; }
  edit(controls: AnalysisControls) {
    if (!this.disposed && !this.locked && this.state.data) this.update({ controls, dirty: true });
  }
  useCurrentControls() {
    if (this.disposed || this.locked || !this.state.data) return;
    this.controlsBaseline = this.state.data.controls;
    this.update({ controls: this.state.data.controls, dirty: false, controlsChanged: false });
  }
  async load(background = false) {
    if (this.disposed || this.locked || (background && (this.loading || this.state.error))) return;
    const sequence = ++this.sequence;
    this.loading = true;
    if (!background) this.update({ busy: true, error: "", notice: "" });
    try {
      const data = await fetchAnalysisDiagnostics(this.fetcher);
      if (sequence !== this.sequence || this.disposed) return;
      const controlsChanged = this.state.dirty && (this.state.controlsChanged
        || JSON.stringify(data.controls) !== JSON.stringify(this.controlsBaseline));
      if (!this.state.dirty) this.controlsBaseline = data.controls;
      this.update({ data, controls: this.state.dirty ? this.state.controls : data.controls, controlsChanged, busy: false, error: "" });
    } catch (error) {
      if (sequence === this.sequence) this.update({ data: null, busy: false, error: message(error) });
    } finally { if (sequence === this.sequence) this.loading = false; }
  }
  async change(change: AnalysisChange) {
    if (this.disposed || this.locked || this.state.busy || !this.state.data || (change.action === "settings" && this.state.controlsChanged)) return;
    this.locked = true;
    const sequence = ++this.sequence;
    this.loading = false;
    this.update({ busy: true, saving: true, error: "", notice: "" });
    let notice = "";
    let error = "";
    try { notice = await changeAnalysis(change, this.fetcher); }
    catch (failure) { error = `${message(failure)} The change may have been applied; check the refreshed state before trying again.`; }
    if (sequence !== this.sequence || this.disposed) { this.locked = false; return; }
    try {
      const data = await fetchAnalysisDiagnostics(this.fetcher);
      if (sequence !== this.sequence || this.disposed) return;
      const settings = change.action === "settings";
      const overridden = settings && !error && JSON.stringify(data.controls) !== JSON.stringify(change.controls);
      if (settings || !this.state.dirty) this.controlsBaseline = data.controls;
      this.update({ data, controls: settings || !this.state.dirty ? data.controls : this.state.controls, dirty: settings ? false : this.state.dirty,
        controlsChanged: settings ? false : this.state.controlsChanged || (this.state.dirty && JSON.stringify(data.controls) !== JSON.stringify(this.controlsBaseline)),
        busy: false, saving: false, error, notice: error ? "" : overridden ? `${notice} Showing the effective controls returned by the server.` : notice });
    } catch (failure) {
      if (sequence === this.sequence) this.update({ data: null, busy: false, saving: false, dirty: change.action === "settings" ? false : this.state.dirty,
        error: `${error || "Change confirmed."} Could not refresh diagnostics: ${message(failure)}` });
    } finally { this.locked = false; }
  }
}

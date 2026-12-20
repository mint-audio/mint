import { changeAdminAccount, listAdminAccounts, type AccountChange, type AccountFilter, type AdminAccount } from "./admin-accounts-api";

export type AccountsState = {
  filter: AccountFilter;
  users: AdminAccount[] | null;
  nextCursor: string | null;
  pending: number | null;
  busy: boolean;
  saving: boolean;
  error: string;
  notice: string;
};

const failureMessage = (error: unknown) => error instanceof Error ? error.message : "The account service could not be reached.";

export class AdminAccountsState {
  state: AccountsState = { filter: "pending", users: null, nextCursor: null, pending: null, busy: false, saving: false, error: "", notice: "" };
  private sequence = 0;
  private disposed = false;
  private locked = false;

  constructor(
    private readonly publish: (state: AccountsState) => void,
    private readonly fetcher: typeof fetch = fetch,
  ) {}

  private update(patch: Partial<AccountsState>) {
    if (this.disposed) return;
    this.state = { ...this.state, ...patch };
    this.publish(this.state);
  }

  dispose() {
    this.disposed = true;
    this.sequence++;
  }

  async load(filter: AccountFilter = this.state.filter, more = false) {
    if (this.locked || this.disposed || (more && (this.state.busy || !this.state.nextCursor))) return;
    const sequence = ++this.sequence;
    const cursor = more ? this.state.nextCursor : null;
    const previous = more ? this.state.users ?? [] : [];
    this.update({ filter, users: more ? previous : null, nextCursor: null, busy: true, error: "", notice: "" });
    try {
      const page = await listAdminAccounts(filter, cursor, this.fetcher);
      if (sequence !== this.sequence || this.disposed) return;
      if (page.users.some((user) => previous.some((old) => old.id === user.id))) throw new Error("The account list changed. Reload it to continue.");
      this.update({ users: [...previous, ...page.users], nextCursor: page.nextCursor, pending: page.pending, busy: false });
    } catch (error) {
      if (sequence === this.sequence) this.update({ users: null, nextCursor: null, pending: null, busy: false, error: failureMessage(error) });
    }
  }

  async change(id: string, change: AccountChange) {
    if (this.locked || this.disposed || this.state.busy || !this.state.users) return;
    this.locked = true;
    const sequence = ++this.sequence;
    const filter = this.state.filter;
    this.update({ busy: true, saving: true, error: "", notice: "" });
    let changeError = "";
    try {
      await changeAdminAccount(id, change, this.fetcher);
    } catch (error) {
      changeError = `${failureMessage(error)} The change may have been applied; check the refreshed list before trying again.`;
    }
    if (this.disposed || sequence !== this.sequence) return;
    try {
      const page = await listAdminAccounts(filter, null, this.fetcher);
      if (this.disposed || sequence !== this.sequence) return;
      this.update({ users: page.users, nextCursor: page.nextCursor, pending: page.pending, busy: false, saving: false,
        error: changeError, notice: changeError ? "" : change.kind === "delete" ? "Account deleted." : "Account updated." });
    } catch (error) {
      if (sequence === this.sequence) this.update({ users: null, nextCursor: null, pending: null, busy: false, saving: false,
        error: `${changeError ? `${changeError} ` : "Account change confirmed. "}Could not refresh accounts: ${failureMessage(error)}` });
    } finally {
      this.locked = false;
    }
  }
}

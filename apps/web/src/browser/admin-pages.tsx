import type { BrowserUser } from "./auth-api";
import type { AdminKind } from "./routes";
import { ImportCredentialsPanel } from "@/components/app/import-credentials-panel";
import { BrowserAdminAccounts } from "./admin-accounts";
import { BrowserAcquisitionAdmin } from "./acquisition-admin";
import { BrowserAnalysisAdmin } from "./analysis-admin";
import { BrowserHealthAdmin } from "./health-admin";
import { BrowserHelpAdmin } from "./help-admin";
import { BrowserPlansAdmin } from "./plans-admin";
import { BrowserPluginsAdmin } from "./plugins-admin";
import { BrowserReportsAdmin } from "./reports-admin";
import { BrowserSourcesAdmin } from "./sources-admin";
import { BrowserStationsAdmin } from "./stations-admin";
import { BrowserWorkersAdmin } from "./workers-admin";
import { BrowserWrappedAdmin } from "./wrapped-admin";

const pages = {
  "admin-accounts": BrowserAdminAccounts, "admin-analysis": BrowserAnalysisAdmin, "admin-health": BrowserHealthAdmin,
  "admin-help": BrowserHelpAdmin, "admin-jobs": BrowserAcquisitionAdmin, "admin-plans": BrowserPlansAdmin, "admin-plugins": BrowserPluginsAdmin,
  "admin-reports": BrowserReportsAdmin, "admin-sources": BrowserSourcesAdmin, "admin-stations": BrowserStationsAdmin, "admin-workers": BrowserWorkersAdmin, "admin-wrapped": BrowserWrappedAdmin,
};

/** The admin portal is a file of its own, so members never download it. */
export function AdminPage({ kind, user }: { kind: AdminKind; user: BrowserUser }) {
  // Where members' imports are set up. The old address of the Google import leads here too.
  if (kind === "admin-spotify" || kind === "admin-youtube") return <>
    <h1 className="sr-only">Import settings</h1>
    <ImportCredentialsPanel provider="spotify" />
  </>;
  const Page = pages[kind];
  return <Page user={user} />;
}

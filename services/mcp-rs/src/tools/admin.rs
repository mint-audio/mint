use super::*;
use crate::schema::*;

pub fn tools() -> Vec<Tool> {
    vec![
        read("accounts_list", "Member accounts", "Accounts filtered by status (pending requests, active, disabled), up to 50 per page with a cursor.",
            object(vec![("status", default(choice(&["pending", "active", "disabled"]), "pending"), false), ("limit", default(int(1, 50), 50), false), ("cursor", uuid(), false)]), "/api/admin/accounts", &[("status", "status"), ("limit", "limit"), ("cursor", "cursor")]).admin(),
        write("account_decide", "Approve or deny an access request", "Approve or deny a pending account request.", object(vec![("id", uuid(), true), ("approve", boolean(), true)]), Method::POST, "/api/admin/accounts/{id}/decision", Body::Rest).admin(),
        write("account_set_status", "Enable or disable an account", "Disable (sign out and block) or re-enable a member.", object(vec![("id", uuid(), true), ("status", choice(&["active", "disabled"]), true)]), Method::POST, "/api/admin/accounts/{id}/status", Body::Rest).destructive().admin(),
        write("account_set_role", "Change an account's role", "Promote a member to admin or demote to user.", object(vec![("id", uuid(), true), ("role", choice(&["user", "admin"]), true)]), Method::POST, "/api/admin/accounts/{id}/role", Body::Rest).destructive().admin(),
        read("acquisition_overview", "Acquisition pipeline overview", "Queue depth and state of the music acquisition pipeline.", object(vec![]), "/api/admin/acquisition-overview", &[]).admin(),
        read("acquisition_jobs", "Acquisition jobs", "Acquisition jobs by state, 50 per page; failed jobs show why, when Mint tries them again by itself, and whether they can be retried.",
            object(vec![("state", choice(&["queued", "running", "complete", "failed", "cancelled"]), false), ("cursor", text(1, 500), false)]), "/api/admin/acquisition-jobs", &[("state", "state"), ("cursor", "cursor")]).admin(),
        write("acquisition_job_retry", "Retry a failed job", "Retry a failed acquisition. `updatedAt` must be the job's current updatedAt, which prevents retrying stale state.",
            object(vec![("trackId", uuid(), true), ("updatedAt", text(1, 100), true)]), Method::POST, "/api/admin/acquisition-jobs/{trackId}/retry", Body::Rest).admin(),
        write("acquisition_jobs_retry_failed", "Retry all failed jobs", "Queue every failed acquisition again.", object(vec![]), Method::POST, "/api/admin/acquisition-jobs/retry-failed", Body::None).admin(),
        read("workers_list", "Download workers", "Volunteer download workers and their status.", object(vec![]), "/api/admin/workers", &[]).admin(),
        read("library_growth_get", "Library growth settings", "Automatic library growth configuration and state.", object(vec![]), "/api/admin/library-growth", &[]).admin(),
        read("djx_admin_get", "DJX admin settings", "DJX voice, persona and model settings.", object(vec![]), "/api/admin/djx", &[]).admin(),
        read("djx_voices", "DJX voices", "Available DJX voices.", object(vec![]), "/api/admin/djx/voices", &[]).admin(),
        read("import_credentials_status", "Import provider setup", "Whether the credentials for one-time imports are configured (secrets are never returned).", object(vec![("provider", choice(&["spotify"]), true)]), "/api/admin/{provider}", &[]).admin(),
        read("analysis_settings", "Audio analysis settings", "Audio analysis scheduling and progress.", object(vec![]), "/api/player/analysis", &[]).admin(),
    ]
}

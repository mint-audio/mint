-- Health: errors grouped into issues, and which apps and screens are used. Everything older than 90 days is removed.
CREATE TABLE public.telemetry_issues (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    fingerprint text NOT NULL UNIQUE,
    app text NOT NULL,
    kind text NOT NULL,
    title text NOT NULL,
    stack text DEFAULT '' NOT NULL,
    -- The newest report: where it happened, on what, and the steps before it.
    latest jsonb DEFAULT '{}'::jsonb NOT NULL,
    release text,
    events bigint DEFAULT 0 NOT NULL,
    status text DEFAULT 'open' NOT NULL,
    reopened boolean DEFAULT false NOT NULL,
    first_seen timestamp with time zone DEFAULT now() NOT NULL,
    last_seen timestamp with time zone DEFAULT now() NOT NULL,
    closed_at timestamp with time zone,
    CONSTRAINT telemetry_issues_status_check CHECK (status IN ('open','resolved','ignored')),
    CONSTRAINT telemetry_issues_kind_check CHECK (kind IN ('crash','error','request','job')),
    CONSTRAINT telemetry_issues_latest_check CHECK (octet_length(latest::text) <= 16384)
);
CREATE INDEX telemetry_issues_status_idx ON public.telemetry_issues (status, last_seen DESC);

CREATE TABLE public.telemetry_issue_days (
    issue_id uuid NOT NULL REFERENCES public.telemetry_issues(id) ON DELETE CASCADE,
    day date NOT NULL,
    events bigint DEFAULT 0 NOT NULL,
    PRIMARY KEY (issue_id, day)
);

CREATE TABLE public.telemetry_issue_users (
    issue_id uuid NOT NULL REFERENCES public.telemetry_issues(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    PRIMARY KEY (issue_id, user_id)
);

CREATE TABLE public.telemetry_active (
    day date NOT NULL,
    app text NOT NULL,
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    release text,
    platform text,
    PRIMARY KEY (day, app, user_id)
);

CREATE TABLE public.telemetry_usage (
    day date NOT NULL,
    app text NOT NULL,
    name text NOT NULL,
    events bigint DEFAULT 0 NOT NULL,
    PRIMARY KEY (day, app, name)
);

-- How far each background collector has read.
CREATE TABLE public.telemetry_cursors (
    name text PRIMARY KEY,
    position bigint NOT NULL
);

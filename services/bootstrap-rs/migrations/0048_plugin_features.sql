-- Plugins that are whole features of Mint (docs/feature-plugins.md). A feature has its row in `plugins` like music
-- from a plugin; what only features need is here.
CREATE TABLE public.plugin_features (
    plugin_id uuid PRIMARY KEY REFERENCES public.plugins(id) ON DELETE CASCADE,
    -- The key of the source it came from. Nothing here is for a plugin with the same id from somebody else.
    maker text,
    -- The server's settings for it; each secret is encrypted on its own.
    settings jsonb DEFAULT '{}'::jsonb NOT NULL,
    secrets jsonb DEFAULT '{}'::jsonb NOT NULL,
    -- When each of its works at set times last ran (Unix milliseconds), and what went wrong.
    ticks jsonb DEFAULT '{}'::jsonb NOT NULL,
    -- How far Mint has read its news.
    epoch text,
    after bigint DEFAULT 0 NOT NULL
);

-- Members as one feature knows them: by a name of their own in each, so that two can't compare.
CREATE TABLE public.plugin_members (
    plugin_id uuid NOT NULL REFERENCES public.plugins(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    alias text NOT NULL UNIQUE,
    enabled boolean DEFAULT true NOT NULL,
    notices boolean DEFAULT true NOT NULL,
    settings jsonb DEFAULT '{}'::jsonb NOT NULL,
    PRIMARY KEY (plugin_id, user_id)
);

-- What a feature has still to hear. Written together with what happened, and gone once it has it.
CREATE TABLE public.plugin_events (
    n bigserial PRIMARY KEY,
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    plugin_id uuid NOT NULL REFERENCES public.plugins(id) ON DELETE CASCADE,
    kind text NOT NULL,
    alias text NOT NULL,
    track_id uuid,
    data jsonb DEFAULT '{}'::jsonb NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL
);
CREATE INDEX plugin_events_next ON public.plugin_events (plugin_id, n);

-- Messages of features to members.
CREATE TABLE public.plugin_notices (
    id bigserial PRIMARY KEY,
    plugin_id uuid NOT NULL REFERENCES public.plugins(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    key text NOT NULL,
    data jsonb NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    seen boolean DEFAULT false NOT NULL,
    UNIQUE (plugin_id, user_id, key)
);
CREATE INDEX plugin_notices_mine ON public.plugin_notices (user_id, at DESC);

-- Plugins: services that offer music by answering plain web addresses. Nothing of theirs runs in Mint.
CREATE TABLE public.plugins (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    -- What the plugin calls itself, the same wherever it runs.
    key text NOT NULL UNIQUE CHECK (length(key) BETWEEN 2 AND 100),
    -- Where its `manifest.json` is. It can hold a personal key, so only administrators see it.
    url text NOT NULL CHECK (length(url) <= 2048),
    manifest jsonb NOT NULL CHECK (jsonb_typeof(manifest) = 'object'),
    enabled boolean DEFAULT true NOT NULL,
    -- It runs on the owner's own network, so Mint may reach it there.
    private boolean DEFAULT false NOT NULL,
    -- Signs the addresses of its pictures, so that Mint fetches only those it named itself.
    secret text DEFAULT (gen_random_uuid()::text || gen_random_uuid()::text) NOT NULL,
    trouble text,
    trouble_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

-- What plugins listed, under the ids that the apps use.
CREATE TABLE public.plugin_items (
    id text PRIMARY KEY CHECK (length(id) <= 64),
    plugin_id uuid NOT NULL REFERENCES public.plugins(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('song', 'album', 'playlist')),
    item_id text NOT NULL CHECK (length(item_id) <= 500),
    data jsonb NOT NULL CHECK (jsonb_typeof(data) = 'object'),
    seen_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX plugin_items_plugin_idx ON public.plugin_items (plugin_id);

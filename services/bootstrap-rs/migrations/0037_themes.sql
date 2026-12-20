-- Themes members made. A theme is data that each client checks again before it uses it.
CREATE TABLE public.themes (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    data jsonb NOT NULL CHECK (jsonb_typeof(data) = 'object'),
    -- Every member can see and use a shared theme.
    shared boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX themes_owner_idx ON public.themes (owner_id, updated_at DESC);
CREATE INDEX themes_shared_idx ON public.themes (updated_at DESC) WHERE shared;

-- What this server looks like to everybody who hasn't picked a theme, including before signing in.
CREATE TABLE public.server_theme (
    only_one boolean DEFAULT true PRIMARY KEY CHECK (only_one),
    data jsonb NOT NULL CHECK (jsonb_typeof(data) = 'object'),
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

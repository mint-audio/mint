ALTER TABLE public.spotify_imports ADD COLUMN "provider" text NOT NULL DEFAULT 'spotify' CHECK (provider IN ('spotify','youtube'));

CREATE TABLE public.youtube_settings (
  id text PRIMARY KEY CHECK (id = 'global'),
  client_id text NOT NULL,
  client_secret_enc text NOT NULL,
  updated_by uuid REFERENCES public.users(id) ON DELETE SET NULL,
  updated_at timestamptz NOT NULL DEFAULT now()
);

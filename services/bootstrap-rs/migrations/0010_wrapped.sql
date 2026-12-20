CREATE TABLE public.wrapped_settings (
  singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
  auto_enabled boolean NOT NULL DEFAULT true,
  last_run_at timestamptz,
  last_run_note text,
  updated_at timestamptz NOT NULL DEFAULT now()
);

INSERT INTO public.wrapped_settings (singleton) VALUES (true);

CREATE TABLE public.wrapped_reports (
  user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
  year integer NOT NULL CHECK (year BETWEEN 2000 AND 2200),
  status text NOT NULL CHECK (status IN ('ready', 'empty')),
  data jsonb NOT NULL,
  playlist_track_ids uuid[] NOT NULL DEFAULT '{}',
  playlist_id uuid REFERENCES public.music_collections(id) ON DELETE SET NULL,
  built_at timestamptz NOT NULL DEFAULT now(),
  delivered_at timestamptz,
  PRIMARY KEY (user_id, year)
);

CREATE INDEX wrapped_reports_delivery_idx ON public.wrapped_reports (year, status, delivered_at);

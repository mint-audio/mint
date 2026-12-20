-- Each listener's weekly mix of songs they never played, kept until the next Monday's is ready.
CREATE TABLE public.music_weekly_mixes (
  user_id uuid PRIMARY KEY REFERENCES public.users(id) ON DELETE CASCADE,
  -- The Monday it was made for; null until the first one is.
  week date,
  songs jsonb DEFAULT '[]'::jsonb NOT NULL,
  -- Video ids of earlier mixes, so a song is offered once.
  offered text[] DEFAULT '{}'::text[] NOT NULL,
  tried_at timestamptz DEFAULT now() NOT NULL
);

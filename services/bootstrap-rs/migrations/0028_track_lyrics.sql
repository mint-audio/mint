-- The words of each song, so that search can find a song by a line of it.
CREATE TABLE public.track_lyrics (
  track_id uuid PRIMARY KEY REFERENCES public.tracks(id) ON DELETE CASCADE,
  -- Timed (LRC) when the timing is known, else plain; null when there are none.
  lyrics text,
  words tsvector,
  -- When to look again for a song without lyrics.
  retry_at timestamptz
);
CREATE INDEX track_lyrics_words_idx ON public.track_lyrics USING gin (words);

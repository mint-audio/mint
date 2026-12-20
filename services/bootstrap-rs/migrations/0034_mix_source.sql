-- What a mix was made from, such as `playlist:<id>` or `mood:party`, so that choosing the same thing again finds it.
ALTER TABLE public.music_mixes ADD COLUMN source text CHECK (char_length(source) BETWEEN 1 AND 300);

-- Mixes made before this are named after their playlist. Two playlists with one name are left alone.
UPDATE public.music_mixes m SET source=(
    SELECT 'playlist:'||min(c.id::text) FROM public.music_collections c
    WHERE c.owner_id=m.owner_id AND btrim(c.title||' mix')=m.title HAVING count(*)=1
);
UPDATE public.music_mixes m SET source=CASE title
    WHEN 'Liked Songs mix' THEN 'liked' WHEN 'Party mix' THEN 'mood:party' WHEN 'Smooth mix' THEN 'mood:smooth'
    WHEN 'Build up mix' THEN 'mood:build' WHEN 'Wind down mix' THEN 'mood:wind' END
WHERE source IS NULL AND NOT EXISTS (
    SELECT 1 FROM public.music_collections c WHERE c.owner_id=m.owner_id AND btrim(c.title||' mix')=m.title
);

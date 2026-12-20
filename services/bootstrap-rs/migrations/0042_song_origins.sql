-- Plugins can also list artists.
ALTER TABLE public.plugin_items DROP CONSTRAINT plugin_items_kind_check;
ALTER TABLE public.plugin_items ADD CONSTRAINT plugin_items_kind_check CHECK (kind IN ('song', 'album', 'playlist', 'artist'));

-- Where a plugin's song came from, its license and whom to name. It stays when the plugin goes.
ALTER TABLE public.tracks ADD COLUMN origin jsonb CHECK (jsonb_typeof(origin) = 'object');

UPDATE public.tracks t SET origin = jsonb_build_object('from', p.manifest->>'name', 'link', NULL, 'license', NULL, 'credit', NULL)
FROM public.plugin_items i JOIN public.plugins p ON p.id = i.plugin_id
WHERE t.catalog_song_key = 'plugin:' || i.id;

-- 'list' is a pasted song list or an exported file: no account behind it.
ALTER TABLE public.spotify_imports DROP CONSTRAINT spotify_imports_provider_check;
ALTER TABLE public.spotify_imports ADD CONSTRAINT spotify_imports_provider_check CHECK (provider IN ('spotify','youtube','list'));

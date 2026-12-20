-- Music from other services comes through plugins: `provider` is the plugin's id, and its name is kept for when it is gone.
ALTER TABLE public.spotify_imports DROP CONSTRAINT spotify_imports_provider_check;
ALTER TABLE public.spotify_imports ADD CONSTRAINT spotify_imports_provider_check CHECK (provider ~ '^[a-z0-9-]{1,64}$');
ALTER TABLE public.spotify_imports ADD COLUMN service_name text;
UPDATE public.spotify_imports SET service_name = 'Spotify' WHERE provider = 'spotify';

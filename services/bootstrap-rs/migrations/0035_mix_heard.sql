-- Mint makes an automatic mix ahead of time for each listener. Once somebody has heard a mix, the next one is a new one.
ALTER TABLE public.music_mixes ADD COLUMN heard boolean DEFAULT false NOT NULL;
UPDATE public.music_mixes SET heard=true;

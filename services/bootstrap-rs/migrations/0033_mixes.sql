-- DJ mixes people made: which songs, in which order, and what was chosen for each. The sound is made from this and can
-- be made again, so only the recipe is kept here. On a playlist, whoever may open the playlist may hear the mix.
CREATE TABLE public.music_mixes (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    owner_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    collection_id uuid REFERENCES public.music_collections(id) ON DELETE SET NULL,
    title text NOT NULL CHECK (char_length(title) BETWEEN 1 AND 200),
    recipe jsonb NOT NULL,
    revision integer DEFAULT 1 NOT NULL,
    -- What nobody kept makes room for new ones.
    kept boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE INDEX music_mixes_owner_idx ON public.music_mixes (owner_id, updated_at DESC);
CREATE INDEX music_mixes_collection_idx ON public.music_mixes (collection_id) WHERE collection_id IS NOT NULL;

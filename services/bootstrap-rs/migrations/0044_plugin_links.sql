-- Plugins mixed: a song, album or artist of a source that has the files (the supplier) is the same as one of a source
-- that describes music (the describer), and gets that one's artist, cover, lyrics, credits and radio. A link is a layer
-- over both: saved songs keep their own data, and it does nothing while either side is gone. So there are no foreign
-- keys to plugins, and what an administrator undid stays undone.
CREATE TABLE public.plugin_links (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    kind text NOT NULL CHECK (kind IN ('song', 'album', 'artist')),
    -- A source as in `source_places` ('program:demo', or the id in a web plugin's manifest), and its song, album or
    -- artist by the id that the apps know: for a supplier that of `plugin_items`.
    supplier text NOT NULL CHECK (length(supplier) BETWEEN 2 AND 120),
    item text NOT NULL CHECK (length(item) BETWEEN 1 AND 64),
    describer text NOT NULL CHECK (length(describer) BETWEEN 2 AND 120),
    described text CHECK (length(described) BETWEEN 1 AND 200),
    -- 'auto': Mint made it. 'manual': an administrator did. 'unsure': only a suggestion, which does nothing until an
    -- administrator takes it. 'none': Mint looked and nothing fits.
    state text DEFAULT 'none' NOT NULL CHECK (state IN ('auto', 'manual', 'unsure', 'none')),
    confidence text CHECK (confidence IN ('sure', 'likely', 'unsure')),
    score real,
    -- Why, for administrators: [{clue, …}] as `acquisition::links::Clue` writes it.
    evidence jsonb DEFAULT '[]'::jsonb NOT NULL CHECK (jsonb_typeof(evidence) = 'array'),
    -- What the describer says, so that pages need not ask it: {name, artist, artistIds, album, albumId, poster,
    -- duration, explicit, year}.
    about jsonb CHECK (jsonb_typeof(about) = 'object'),
    -- The file doesn't say whether it is explicit and the described song is clean: see `Fit::single`.
    single boolean DEFAULT false NOT NULL,
    -- What the supplier said when this was decided, and the describer's version: another one means deciding again.
    fingerprint text CHECK (length(fingerprint) <= 200),
    -- What an administrator undid: Mint never links these by itself again.
    refused text[] DEFAULT '{}'::text[] NOT NULL CHECK (cardinality(refused) <= 100),
    made_by uuid REFERENCES public.users(id) ON DELETE SET NULL,
    checked_at timestamp with time zone DEFAULT now() NOT NULL,
    -- When the background job may look again; NULL never by itself, as for a link by hand.
    look_at timestamp with time zone DEFAULT now(),
    CHECK ((described IS NULL) = (state = 'none')),
    UNIQUE (supplier, item, describer)
);
CREATE INDEX plugin_links_described_idx ON public.plugin_links (describer, described) WHERE state IN ('auto', 'manual');
CREATE INDEX plugin_links_item_idx ON public.plugin_links (item) WHERE state IN ('auto', 'manual');
CREATE INDEX plugin_links_look_idx ON public.plugin_links (look_at) WHERE look_at IS NOT NULL;
-- An album's linked songs, for its badges and when it is undone.
CREATE INDEX plugin_links_album_idx ON public.plugin_links ((about->>'albumId')) WHERE kind = 'song';
-- Pages find the songs of a supplier also by the name the describer gives them.
CREATE INDEX plugin_links_name_idx ON public.plugin_links (lower(about->>'name')) WHERE kind = 'song' AND state IN ('auto', 'manual');

-- Which source describes the music of a supplier. NULL: Mint's catalog where there is one. '': nobody.
ALTER TABLE public.source_places ADD COLUMN described_by text CHECK (described_by = '' OR length(described_by) BETWEEN 2 AND 120);

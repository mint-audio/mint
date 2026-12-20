-- How often an answer from outside was already kept here, by day and sort, for the Health page.
CREATE TABLE public.cache_days (
    day date NOT NULL,
    cache text NOT NULL,
    hits bigint DEFAULT 0 NOT NULL,
    -- Answered at once while a newer copy was fetched.
    stale bigint DEFAULT 0 NOT NULL,
    misses bigint DEFAULT 0 NOT NULL,
    failed bigint DEFAULT 0 NOT NULL,
    refreshed bigint DEFAULT 0 NOT NULL,
    PRIMARY KEY (day, cache)
);

-- When a song that failed for a passing reason is tried again. Null when it will not be.
ALTER TABLE public.acquisition_jobs ADD COLUMN retry_at timestamp with time zone;
-- One of many songs asked for together, such as an import. Songs asked for one by one go first.
ALTER TABLE public.acquisition_jobs ADD COLUMN bulk boolean DEFAULT false NOT NULL;

CREATE INDEX acquisition_retry_idx ON public.acquisition_jobs USING btree (retry_at)
    WHERE (state = 'failed'::text AND retry_at IS NOT NULL);
-- Finds when each person last had a turn.
CREATE INDEX acquisition_turn_idx ON public.acquisition_jobs USING btree (requested_by, updated_at)
    WHERE (state = ANY (ARRAY['running'::text, 'complete'::text, 'failed'::text]));

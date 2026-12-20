-- Failures that keep somebody from hearing music come first on the Health page.
ALTER TABLE public.telemetry_issues ADD COLUMN critical boolean DEFAULT false NOT NULL;
UPDATE public.telemetry_issues SET critical=true WHERE kind='crash' OR (app='jobs' AND title<>'Request cancelled');

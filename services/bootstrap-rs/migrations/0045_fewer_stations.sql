-- Every new Mint came with the radio stations of a video game. They go now, unless somebody saved
-- one or an administrator changed it. Songs that no station lists any more go with them.
DELETE FROM public.stations s
WHERE s.category = 'Grand Theft Auto VI'
  AND s.id IN (
    'flash-fm', 'afrobank-fm', 'back-country-radio', 'circoloco-records-radio', 'cocoteo-fm',
    'dirty-south-classics', 'emotion-98-3', 'gloriana-blues-radio', 'honey-fm', 'kaleidoscope-fm',
    'leonida-jazz-radio', 'radio-la-ola', 'radio-on-u', 'stockyard-fm', 'symphony-fm',
    'the-chamber-106-6', 'the-vault-radio', 'vice-city-fm', 'vice-city-rap-radio', 'v-rock',
    'worldwide-fm', 'bodega-the-dj', 'dj-stevie-j', 'the-sniper-of-la-perle'
  )
  AND s.updated_at = s.created_at
  AND NOT EXISTS (SELECT 1 FROM public.saved_stations v WHERE v.station_id = s.id);

DELETE FROM public.station_songs g
WHERE NOT EXISTS (SELECT 1 FROM public.station_tracks k WHERE k.title = g.title AND k.artist = g.artist);

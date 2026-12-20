// A stand-in for plugins that are features, for the visual fixture: a garden with every block, field and tap.
// MINT_VISUAL_FEATURES says how many there are (one if unset, none with 0).
const many = Number(process.env.MINT_VISUAL_FEATURES ?? 1);
const id = "garden", pictures = "/api/plugins/30000000-0000-4000-8000-000000000001/picture?url=";
const hues = [[232, 92, 128], [246, 178, 60], [128, 104, 232], [64, 150, 236], [240, 120, 70], [220, 80, 190]];
const settings = { on: true, notices: true, values: { auto: true, name: "Alex’s garden", speed: "usual" } };
const server = { waterings: 3, weather: "rain", quiet: "22:00", note: "" };
const notices = [
  { id: 2, feature: id, title: "Robin watered Tidal Glass", text: "It is in bloom now.", icon: "drop", picture: `${pictures}flower-1.png`, page: "plant", item: "p1", seen: false, at: new Date(Date.now() - 9e5).toISOString() },
  { id: 1, feature: id, title: "Your bouquet of the week is ready", text: null, icon: "gift", picture: null, page: "bouquet", item: null, seen: true, at: new Date(Date.now() - 2e8).toISOString() },
];
const page = (id, name, icon, menu = false, admin = false) => ({ id, name, icon, menu, admin });
const session = () => [
  { id, name: "Song Garden", icon: "flower", colors: ["#1f8f5f", "#e8a93a"], on: settings.on, pages: [page("garden", "Garden", "flower", true), page("plant", "Plant", "sprout"), page("book", "Flower book", "book"), page("bouquet", "Bouquet", "gift"), page("empty", "Empty garden", "sprout"), page("caretaker", "The gardens", "shield", false, true)],
    home: true, panel: { name: "Plant", icon: "sprout" }, actions: [{ id: "plant", name: "Plant in my garden", icon: "sprout", on: ["song", "album"] }], notices: true, unseen: notices.filter(({ seen }) => !seen).length },
  ...[["Daily Quiz", "game", "#5b3fd1", "#e0457b"], ["Practice Room with a Very Long Name", "mic", "#a8323e", "#e88b3a"], ["Weather Radio", "cloud", "#2f6fb5", "#58b7c9"], ["Vinyl Shelf", "disc", "#3a3a44", "#8a6f4e"]].slice(0, many - 1).map(([name, icon, from, to], at) => (
    { id: `other-${at}`, name, icon, colors: [from, to], on: true, pages: [page("start", "Start", icon, true)], home: at === 0, panel: at < 2 ? { name: name.slice(0, 20), icon } : null, actions: [], notices: false, unseen: 0 })),
].slice(0, many);

/** A bed under the sky, or one flower, as plain coloured pixels. */
export function drawing(name) {
  const flower = /^flower-(\d+)/.exec(name), width = flower ? 320 : 720, height = flower ? 320 : 450, pixels = Buffer.alloc(height * (width * 3 + 1));
  const plants = flower ? [[160, 130, 88, Number(flower[1])]] : Array.from({ length: 9 }, (_, at) => [60 + at * 76, 205 + (at * 53) % 80, 24 + (at * 7) % 16, at]);
  for (let y = 0, put = 0; y < height; y++) {
    put++;
    for (let x = 0; x < width; x++) {
      const ground = y > height * (flower ? 0.82 : 0.7) + Math.sin(x / 60) * 6;
      let color = ground ? [104 - y / 12, 74 - y / 20, 52] : flower ? [34 + y / 6, 92 + y / 5, 84 + y / 8] : [120 + y / 4, 190 + y / 9, 226 - y / 12];
      for (const [cx, cy, size, kind] of plants) {
        const far = Math.hypot(x - cx, y - cy), angle = Math.atan2(y - cy, x - cx), petals = 5 + kind % 4;
        if (Math.abs(x - cx - Math.sin(y / 40) * 3) < size / 12 && y > cy && !ground) color = [48, 120, 62];
        if (far < size * (0.72 + 0.28 * Math.cos(angle * petals))) color = hues[kind % hues.length].map((part) => part * (1.08 - far / size * 0.35));
        if (far < size * 0.24) color = [255, 214, 96];
      }
      for (const part of color) pixels[put++] = Math.max(0, Math.min(255, part));
    }
  }
  return { width, height, pixels };
}

function screens(tracks) {
  const track = (at) => ({ id: tracks[at].id, title: tracks[at].title, artist: tracks[at].artist, album: tracks[at].album, thumb: tracks[at].thumb, seconds: 30 + at * 17, explicit: at === 2 });
  const song = (at, note) => ({ track: track(at), ...(note ? { note } : {}) }), stages = ["Seed", "Sprout", "Bud", "In bloom"];
  const plant = (at) => ({ title: tracks[at % 12].title, text: tracks[at % 12].artist, picture: `${pictures}flower-${at % 12}.png`, badge: stages[at % 4], tap: { page: "plant", item: `p${at % 12}` }, play: [song(at % 12)] });
  const tabs = { kind: "tabs", tabs: [{ name: "Garden", page: "garden" }, { name: "Flower book", page: "book" }, { name: "Bouquet", page: "bouquet" }, { name: "Empty garden", page: "empty" }] };
  return {
    garden: () => ({ title: "Garden", tint: `${pictures}bed.png`, more: [{ label: "Say the magic word", icon: "sparkles", tap: { sheet: { title: "The magic word", blocks: [{ kind: "text", text: "Every garden has one. It is **open**." }, { kind: "form", act: "word", button: "Say it", fields: [{ id: "word", kind: "text", label: "Word", value: "", placeholder: "Try one" }] }] } } }, { label: "Copy a link", icon: "list", tap: { link: "garden" } }],
      blocks: [
        { kind: "hero", kicker: "Song Garden", title: String(settings.values.name), text: "12 plants, 3 in bloom", picture: `${pictures}flower-3.png`, buttons: [{ label: "Play my garden", icon: "play", tone: "main", tap: { play: [0, 3, 6, 9].map((at) => song(at)) } }, { label: "Save as playlist", icon: "plus", tap: { playlist: { name: "My garden", songs: [tracks[0].id, tracks[3].id] } } }] },
        tabs,
        { kind: "scene", picture: `${pictures}bed.png`, ratio: 1.6, alt: "A bed with nine flowers under a clear sky", spots: Array.from({ length: 9 }, (_, at) => ({ x: (60 + at * 76) / 720 - 0.05, y: 0.36, w: 0.1, h: 0.36, label: `${tracks[at].title}, ${stages[at % 4].toLowerCase()}`, tap: { page: "plant", item: `p${at}` } })) },
        { kind: "stats", stats: [{ value: "3", label: "in bloom", icon: "flower", tone: "accent" }, { value: "9", label: "growing", icon: "sprout" }, { value: "48", label: "waterings", icon: "drop" }] },
        { kind: "songs", title: "Thirsty today", songs: [song(1, "Not heard for 6 days"), song(4), song(2)] },
        { kind: "bars", title: "Waterings", text: "The last 14 days", bars: Array.from({ length: 14 }, (_, at) => ({ label: ["M", "T", "W", "T", "F", "S", "S"][at % 7], value: (at * 5) % 9, text: `${(at * 5) % 9} waterings` })) },
        { kind: "cards", title: "Growing well", text: "Watered this week", as: "shelf", cards: Array.from({ length: 8 }, (_, at) => plant(at)) },
        { kind: "notice", tone: "accent", icon: "rain", title: "It rains tonight", text: "Every plant gets a little water.", button: { label: "What is rain?", tap: { sheet: { title: "Rain", blocks: [{ kind: "text", text: "It falls at night, and it counts as one watering." }, { kind: "buttons", buttons: [{ label: "Read more", tap: { web: "https://example.org/" } }] }] } } } },
      ] }),
    plant: (item = "p1") => { const at = Number(item.slice(1)) % 12 || 0; return { title: "Plant", more: [{ label: "Rename", icon: "pencil", tap: { sheet: { title: "Rename", blocks: [{ kind: "form", act: "rename", with: { plant: item }, button: "Save", fields: [{ id: "name", kind: "text", label: "Name", value: tracks[at].title, max: 40, help: "Only you see it." }] }] } } }], blocks: [
      { kind: "hero", kicker: stages[at % 4], title: tracks[at].title, text: `Grown from ${tracks[at].artist}`, picture: `${pictures}flower-${at}.png`, round: true, buttons: [{ label: "Water", icon: "drop", tone: "main", tap: { act: "water", with: { plant: item } } }, { label: "Dig up", icon: "trash", tone: "danger", tap: { act: "dig", with: { plant: item }, ask: { title: "Dig this plant up?", text: "It doesn’t come back.", yes: "Dig up", danger: true } } }] },
      { kind: "progress", label: "To the next bloom", value: 0.6, text: "3 of 5" }, { kind: "progress", label: "Growing while it plays", live: { from: 0.6, to: 0.8 }, tone: "good", value: 0.6 },
      { kind: "songs", title: "Its song", songs: [song(at)] },
      { kind: "rows", title: "Diary", rows: [{ title: "Watered by Robin", text: "Yesterday", icon: "drop", badge: "New" }, { title: "Sprouted", text: "Last Friday", icon: "sprout", tone: "good", value: "Day 3" }, { title: "Keep it warm", icon: "sun", switch: { on: true, act: "warm" } }, { title: "Its neighbour", text: "A lot of words that don’t fit on one line of a phone, so that they have to go on below", picture: `${pictures}flower-2.png`, tap: { page: "plant", item: "p2" }, menu: [{ label: "Water", tap: { act: "water", with: { plant: "p2" } } }, { label: "Dig up", tone: "danger", tap: { act: "dig" } }] }] },
    ] }; },
    book: () => ({ title: "Flower book", blocks: [tabs, { kind: "heading", title: "All flowers", text: "300 of them", button: { label: "Bouquet", tap: { page: "bouquet" } } }, { kind: "cards", as: "grid", cards: Array.from({ length: 300 }, (_, at) => plant(at)) }] }),
    bouquet: () => ({ title: "Bouquet", colors: ["#b2456e", "#e8a93a"], blocks: [tabs, { kind: "cards", as: "feature", cards: [{ kicker: "This week", title: "Seven flowers with a name that takes two lines", text: "From Monday on", picture: `${pictures}flower-5.png`, colors: ["#b2456e", "#e8a93a"], tap: { act: "water" }, play: [song(5)] }, { kicker: "Last week", title: "Rainy days", icon: "rain", tap: { page: "garden" } }] },
      { kind: "form", act: "bouquet", button: "Tie it", fields: [{ id: "name", kind: "text", label: "Name", value: "Sunday bouquet" }, { id: "note", kind: "text", long: true, label: "A few words", value: "", placeholder: "For whom?" }, { id: "size", kind: "slider", label: "How many flowers", min: 3, max: 12, step: 1, value: 7 }, { id: "price", kind: "number", label: "Days it stays fresh", min: 1, max: 30, value: 7 }, { id: "day", kind: "choice", label: "Day", value: "sun", options: [{ value: "sat", label: "Saturday" }, { value: "sun", label: "Sunday" }] }, { id: "at", kind: "time", label: "At", value: "09:30" }, { id: "wrap", kind: "switch", label: "Wrap it in paper", help: "Looks nicer.", value: true }, { id: "code", kind: "secret", label: "Florist’s code", saved: true }] },
      { kind: "buttons", buttons: [{ label: "Open Liked Songs", icon: "heart", tap: { open: "liked" } }, { label: "Copy a poem", tap: { copy: "Roses are red" } }] }] }),
    empty: () => ({ title: "Garden", blocks: [tabs, { kind: "empty", icon: "sprout", title: "Nothing grows here yet", text: "Finish any song and something will come up.", button: { label: "Find a song", tap: { open: "search" } } }] }),
    caretaker: () => ({ title: "The gardens", blocks: [{ kind: "stats", stats: [{ value: "4", label: "gardens" }, { value: "213", label: "plants" }, { value: "1", label: "trouble", tone: "warn", icon: "shield" }] }, { kind: "rows", title: "Gardeners", rows: [{ title: "Robin", text: "64 plants", icon: "person", value: "Today" }, { title: "Sam", text: "12 plants", icon: "person", value: "Monday" }] }, { kind: "notice", tone: "warn", title: "The painter is slow", text: "Pictures take longer than usual." }] }),
    start: () => ({ title: "Start", blocks: [{ kind: "hero", title: "Daily Quiz", text: "Guess the song from one second", buttons: [{ label: "Play", tone: "main", tap: { act: "water" } }] }, { kind: "text", text: "A new one every day." }] }),
  };
}

const mine = () => ({ on: settings.on, notices: settings.notices, knows: ["Learns which songs you finish and like. Never during a private session."], fields: [{ id: "auto", kind: "switch", label: "Plant songs when I finish them", value: settings.values.auto }, { id: "name", kind: "text", label: "Name of the garden", value: settings.values.name, max: 40 }, { id: "speed", kind: "choice", label: "How fast things grow", value: settings.values.speed, options: [{ value: "slow", label: "Slowly" }, { value: "usual", label: "As usual" }, { value: "fast", label: "Fast" }] }] });
const whole = () => ({ fields: [{ id: "waterings", kind: "slider", label: "Waterings a day", min: 1, max: 10, step: 1, value: server.waterings }, { id: "quiet", kind: "time", label: "Night starts at", value: server.quiet }, { id: "key", kind: "secret", label: "Weather key", saved: true }], asks: ["Learns which songs members finish and like.", "Keeps a folder of its own on this server."],
  services: [{ id: "painter", name: "Painter", about: "Draws the flowers", ok: true, text: "Running" }, { id: "weather", name: "Weather", about: "Makes it rain", ok: false, text: "Starting again" }], schedule: [{ id: "night", name: "Night in the garden", last: new Date(Date.now() - 4e7).toISOString(), next: new Date(Date.now() + 4e7).toISOString(), trouble: null }], waiting: 2, trouble: null, troubleAt: null, pages: [page("caretaker", "The gardens", "shield", false, true)] });

/** The answer to a request about features, `undefined` if it is about something else. */
export async function featureAnswer(path, method, q, body, tracks) {
  if (path === "/api/browser-auth/session") return many ? { features: session() } : {};
  if (!path.startsWith("/api/features/") || !many) return undefined;
  const say = (say, more = {}) => ({ say, ...more }), [, , , who, what, name, item] = path.split("/");
  if (who === "home") return { cards: [{ feature: id, card: { kicker: "Song Garden", title: "Tidal Glass is in bloom", text: "3 plants are thirsty", picture: `${pictures}flower-1.png`, tap: { page: "garden" }, play: [{ track: { id: tracks[1].id, title: tracks[1].title } }] } }, ...(many > 1 ? [{ feature: "other-0", card: { title: "Today’s quiz waits for you", icon: "game", tap: { page: "start" } } }] : [])] };
  if (who === "notices") { if (what === "seen") for (const notice of notices) notice.seen = true; return { notices }; }
  if (what === "screen") return screens(tracks)[name]?.(item) ?? { error: "This isn’t here any more.", status: 404 };
  if (what === "panel") { const at = tracks.findIndex((track) => track.id === q.get("song")); return at < 0 ? { blocks: [] } : { blocks: [{ kind: "hero", title: tracks[at].title, text: "A bud. Two more plays and it blooms.", picture: `${pictures}flower-${at}.png`, buttons: [{ label: "Water", icon: "drop", tone: "main", tap: { act: "water" } }] }, { kind: "progress", label: "Growing while it plays", live: { from: 0.5, to: 1 }, value: 0.5 }, { kind: "rows", rows: [{ title: "Watered by Robin", text: "Yesterday", icon: "drop" }, { title: "Open its page", icon: "flower", tap: { page: "plant", item: `p${at}` } }] }] }; }
  if (what === "settings") { if (method === "PUT") { const { values, ...rest } = body; Object.assign(settings, rest); Object.assign(settings.values, values); } return mine(); }
  if (what === "server") { if (method === "PUT") Object.assign(server, body.values); return whole(); }
  if (what === "erase" || what === "run") return { ok: true };
  if (what === "act") switch (body.act) {
    case "word": return body.input?.word === "open" ? say("The gate opens.", { close: true }) : { error: "That isn’t it. Try again.", field: "word", status: 422 };
    case "warm": return { error: "The sun has gone down. Try again tomorrow.", status: 422 };
    case "rename": return say("Renamed.", { close: true, refresh: true });
    case "dig": return say("Gone.", { do: [{ page: "garden" }] });
    default: return say(body.act === "plant" ? "Planted in your garden." : "Watered.", { refresh: true });
  }
  return undefined;
}

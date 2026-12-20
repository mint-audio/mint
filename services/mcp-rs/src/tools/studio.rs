//! Stations, mixes, themes and the help: the places in Mint where people ask an AI to make something.
use super::*;
use crate::{help, schema::*};

fn mix_song() -> Value {
    object(vec![
        ("title", text(1, 300), true),
        ("artist", text(1, 300), true),
        ("stay", described(choice(&["short", "medium", "long"]), "How long the song plays"), false),
        ("into", described(choice(&["swap", "tease", "drop", "fade"]), "How it goes over into the next one"), false),
    ])
}

/// The first JSON object in a prompt's answer format is what its own route reads; tools hand over the object itself.
async fn as_text(api: &Api, path: &str, spec: Value, rest: Value) -> Result<Value, ApiError> {
    let mut body = rest;
    body["text"] = spec.to_string().into();
    api.post(path, body).await
}

pub fn tools() -> Vec<Tool> {
    let station = object(vec![
        ("id", described(text(2, 60), "Lowercase words joined by -"), true),
        ("title", text(1, 60), true),
        ("subtitle", text(1, 100), true),
        ("description", text(1, 500), true),
        ("category", described(text(1, 40), "The shelf it sits on"), true),
        ("cover", object(vec![
            ("title", described(text(1, 60), "Big words on the cover; \\n starts a line"), true), ("caption", text(0, 40), true),
            ("paper", described(text(7, 7), "#rrggbb"), true), ("ink", described(text(7, 7), "#rrggbb, easy to read on paper"), true), ("accent", described(text(7, 7), "#rrggbb"), true),
            ("pattern", text(2, 40), true),
        ]), true),
        ("tracks", list(object(vec![("title", text(1, 300), true), ("artist", text(1, 300), true)]), 5, 100), true),
    ]);
    vec![
        read("stations_list", "Stations", "The stations, mixtapes and charts of this Mint.", object(vec![]), "/api/music/stations", &[]),
        read("station_get", "Open a station", "One station with its songs.", object(vec![("id", text(1, 200), true)]), "/api/music/stations/{id}", &[]),
        write("station_brief", "Plan a station", "What people here like to play, the existing stations and the exact station format with its cover patterns. Read this before station_create.",
            object(vec![("idea", text(0, 1000), false), ("stations", default(int(1, 10), 1), false), ("songs", default(int(10, 100), 30), false)]), Method::POST, "/api/admin/stations/brief", Body::Rest).admin().reads(),
        custom("station_create", "Make a station", "Add a station for everyone, hidden until it is published. Songs are real, by title and artist, best first.", false,
            object(vec![("station", station, true), ("publish", default(boolean(), false), false)]), |api, args, _| {
                Box::pin(async move {
                    let mut station = args["station"].clone();
                    station["kind"] = "station".into();
                    as_text(&api, "/api/admin/stations/import", json!({"version": 1, "stations": [station]}), json!({"check": false, "replace": false, "publish": args["publish"]})).await
                })
            }).admin(),
        read("mixes_list", "Mixes", "The member's DJ mixes.", object(vec![]), "/api/player/mixes", &[]),
        write("mix_songs", "Choose songs for a mix", "The member's songs that can be mixed, with their speed (BPM), key and energy, and advice for an order that flows. Read this before mix_create.",
            object(vec![("idea", text(0, 600), false), ("songs", default(int(2, 16), 8), false)]), Method::POST, "/api/player/mixes/brief", Body::Rest).reads(),
        custom("mix_create", "Make a mix", "Make a DJ mix from songs that mix_songs listed, in this order. It takes Mint a minute or two; the member can watch it at /app/mix.", false,
            object(vec![("title", text(1, 60), true), ("vibe", choice(&["smooth", "build", "party", "wind"]), true), ("bold", default(choice(&["subtle", "club", "wild"]), "club"), false), ("songs", list(mix_song(), 2, 16), true),
                ("best", described(default(boolean(), true), "Let Mint reorder the songs so that they fit better"), false)]), |api, args, _| {
                Box::pin(async move {
                    let spec = json!({"version": 1, "title": args["title"], "vibe": args["vibe"], "boldness": args["bold"], "songs": args["songs"]});
                    as_text(&api, "/api/player/mixes/answer", spec, json!({"check": false, "best": args["best"]})).await
                })
            }),
        write("mix_from", "Make a mix of a playlist", "Make a DJ mix out of a playlist, an album or the liked songs. Mint chooses the songs that go together.",
            object(vec![
                ("title", text(1, 60), true),
                ("from", object(vec![("collection", tagged("kind", vec![("liked", vec![]), ("playlist", vec![("id", uuid(), true)]), ("album", vec![("id", text(1, 200), true)])]), true)]), true),
                ("vibe", choice(&["smooth", "build", "party", "wind"]), true), ("size", default(int(2, 16), 10), false),
            ]), Method::POST, "/api/player/mixes", Body::Rest),
        read("themes_list", "Themes", "The member's own themes, the ones other members share and the one this Mint opens with.", object(vec![]), "/api/themes", &[]),
        custom("theme_create", "Make a theme", "Make a theme for the app. It appears under Settings → Look, where the member puts it on. Pick colors that are easy to read: text on bg, surface and elevated needs a contrast of 4.5, ink on accent as well. Be bold with layout; it changes the app more than colors do.", false,
            object(vec![
                ("name", text(1, 40), true),
                ("colors", object(["bg", "surface", "elevated", "hover", "line", "text", "muted", "accent", "ink", "danger"].into_iter().map(|key| (key, described(text(7, 7), "#rrggbb"), true)).collect()), true),
                ("font", choice(&["usual", "pixel", "block", "terminal", "mono", "serif", "round", "wide", "hand"]), true),
                ("heading", choice(&["usual", "pixel", "block", "terminal", "mono", "serif", "round", "wide", "hand"]), true),
                ("roundness", described(number(0.0, 2.0), "0 is square, 1 usual"), true),
                ("edge", choice(&["soft", "line", "bevel", "glow"]), true),
                ("texture", choice(&["none", "blocks", "grid", "scanlines", "dots", "paper", "wood", "checker", "stars"]), true),
                ("glow", described(list(text(7, 7), 0, 3), "Soft lights behind the pages, #rrggbb"), true),
                ("app", object(vec![("name", text(1, 24), true), ("mark", described(text(0, 8), "One emoji or nothing"), true)]), true),
                ("layout", object(vec![
                    ("nav", choice(&["side", "right", "top", "dock"]), true), ("player", choice(&["bar", "top", "float", "deck"]), true), ("frame", choice(&["none", "window", "panel"]), true),
                    ("cards", choice(&["cover", "slot", "record", "photo", "icon", "line"]), true), ("covers", described(choice(&["usual", "pixel", "dither", "tone"]), "How album art is redrawn"), true),
                    ("features", choice(&["color", "plain", "menu"]), true), ("pixelIcons", boolean(), true),
                ]), true),
                ("words", described(object(["home", "search", "mix", "library", "greeting"].into_iter().map(|key| (key, text(0, 30), true)).collect()), "What the places are called; empty keeps the usual name"), true),
            ]), |api, args, _| {
                Box::pin(async move {
                    let mut theme = args;
                    theme["backdrop"] = "theme".into();
                    theme["look"] = "plain".into();
                    api.post("/api/themes", json!({"theme": theme, "shared": false})).await
                })
            }),
        read("help_search", "Search the help", "Find articles about how Mint works and what it can do.", object(vec![("query", text(1, 100), true)]), "/api/help/search", &[("query", "q")]),
        read("help_read", "Read a help article", "One article, by the name the search or the list gives.", object(vec![("slug", text(1, 60), true)]), "/api/help/articles/{slug}", &[]),
        read("help_gaps", "Unanswered questions", "What members searched the help for without finding it, and articles they found unhelpful.", object(vec![]), "/api/admin/help", &[]).admin(),
        custom("help_write", "Write a help article", "Save a help article as a draft. An administrator reads and publishes it in the admin portal. Plain words, short steps, Markdown.", false,
            object(vec![("slug", described(text(1, help::SLUG), "Lowercase words joined by -; the name of an existing article replaces it"), true), ("title", text(1, 100), true), ("summary", text(1, 200), true), ("topic", text(1, 40), true), ("body", text(20, 20_000), true)]), |api, args, _| {
                Box::pin(async move {
                    let slug = segment(str_arg(&args, "slug")?);
                    let mut article = args.clone();
                    article.as_object_mut().map(|article| article.remove("slug"));
                    article["published"] = false.into();
                    api.send(Method::PUT, &format!("/api/admin/help/{slug}"), &[], Some(article)).await
                })
            }).admin(),
    ]
}

//! Reads the pages people open most again before anyone has to see them old.
use super::*;
use axum::{body::Body, http::Request, Router};
use std::{collections::HashMap, time::Instant};
use tower::ServiceExt;

const FIRST: Duration = Duration::from_secs(120);
/// At most this often, so that keeping pages new never becomes the larger part of the requests.
const PAUSE: Duration = Duration::from_secs(45);
const SAVE_EVERY: u32 = 7;
/// After trying one, whatever came of it.
const AGAIN: Duration = Duration::from_secs(3 * 60 * 60);

/// Where a cached page comes from. Searches and credits wait for whoever asks next.
fn path(key: &str) -> Option<String> {
    let (kind, id) = key.split_once(':')?;
    Some(match kind {
        "artist" => format!("/v1/ytmusic/artists/{id}"),
        "releases" => format!("/v1/ytmusic/artists/{id}/releases"),
        "chart" => format!("/v1/ytmusic/charts/{id}"),
        "album" => format!("/v1/ytmusic/albums/{}", id.strip_prefix("v2:")?),
        "songs" => {
            let (id, limit) = id.rsplit_once(':')?;
            format!("/v1/ytmusic/artists/{id}/songs?limit={limit}")
        }
        _ => return None,
    })
}

pub(crate) fn keep_popular(router: Router, access: &SearchAccess) {
    let (pages, kind) = (access.pages.clone(), access.kind);
    if access.client.is_none() || tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(FIRST).await;
        let mut tried: HashMap<String, Instant> = HashMap::new();
        for round in 0u32.. {
            tried.retain(|_, at| at.elapsed() < AGAIN);
            let next = pages
                .due(|key| path(key).map(|_| kind(key)), tried.len() + 1)
                .into_iter()
                .find(|key| !tried.contains_key(key));
            if let Some(key) = next {
                refresh(router.clone(), &key).await;
                tried.insert(key, Instant::now());
            }
            if round % SAVE_EVERY == 0 {
                let pages = pages.clone();
                if let Ok(Err(reason)) = tokio::task::spawn_blocking(move || pages.save_popular()).await {
                    eprintln!("cache: the list of popular pages was not saved: {reason}");
                }
            }
            tokio::time::sleep(PAUSE).await;
        }
    });
}

/// Opens the page as a background reader, which finds it old and replaces it.
pub(super) async fn refresh(router: Router, key: &str) {
    let request = path(key).and_then(|path| {
        Request::get(path).header(crate::BACKGROUND_HEADER, "1").body(Body::empty()).ok()
    });
    if let Some(request) = request {
        let _ = router.oneshot(request).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_popular_page_knows_its_address() {
        for (key, expected) in [
            ("artist:UCa", Some("/v1/ytmusic/artists/UCa")),
            ("releases:UCa", Some("/v1/ytmusic/artists/UCa/releases")),
            ("songs:UCa:200", Some("/v1/ytmusic/artists/UCa/songs?limit=200")),
            ("album:v2:MPREb_1", Some("/v1/ytmusic/albums/MPREb_1")),
            ("album:MPREb_1", None),
            ("chart:us", Some("/v1/ytmusic/charts/us")),
            ("credits:abc", None),
            ("search:v3:song:20::a", None),
        ] {
            assert_eq!(path(key).as_deref(), expected, "{key}");
        }
    }
}

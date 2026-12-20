//! A plugin that serves one made-up recording for every video, and what it says when there is none.

use mint_plugin::{
    download::Error,
    fake::{Fake, Served},
};

/// The video a plugin refuses without naming a cause.
pub const REFUSED: &str = "genericerr1";

/// Serves `audio`, as `codec`; a source without audio when it is empty.
pub async fn serving(audio: Vec<u8>, codec: &str) -> Fake {
    serving_video(Served::audio(audio, codec)).await
}

pub async fn serving_video(served: Served) -> Fake {
    let fake = Fake::start().await;
    fake.on_download(move |video| match video {
        REFUSED => Err(Error::Unplayable),
        _ if served.audio.is_empty() => Err(Error::NoAudioFormat),
        _ => Ok(served.clone()),
    });
    fake
}

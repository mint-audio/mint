//! Asking a plugin something, on the web or next to Mint. A plugin's answers name more addresses, so Mint makes sure none
//! of them leads into the owner's own network; only a plugin that an administrator added from there may be reached there.
use super::*;
use mint_plugin::{catalog::{Failure, MAX_ANSWER, MAX_PICTURE}, Audio, Unreachable};
use reqwest::{dns, redirect};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

const REDIRECTS: usize = 5;
/// Many plugins close a connection that has had nothing to do for five seconds, and the job that links music asks every
/// six. A connection that waited longer than this isn't used again, so that a question doesn't go down one that is closing.
const IDLE: Duration = Duration::from_secs(4);

/// Why a plugin gave nothing.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Trouble {
    /// It says that there is no such thing. That is an answer, so asking again is no use.
    Missing,
    /// It didn't work, in words for an administrator.
    Broken(String),
}

impl Trouble {
    pub fn new(text: impl Into<String>) -> Self { Self::Broken(text.into()) }

    pub fn text(&self) -> &str {
        match self { Self::Missing => "The plugin doesn’t have it.", Self::Broken(text) => text }
    }
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        Self::new(match failure {
            Failure::Missing => return Self::Missing,
            Failure::Unreachable(Unreachable::Transport) => "It couldn’t be reached.",
            Failure::Unreachable(Unreachable::Timeout) => "It took too long to answer.",
            Failure::Unreachable(Unreachable::ResponseTooLarge) => "Its answer is too large.",
            Failure::Unreachable(Unreachable::InvalidResponse) => "Its answer makes no sense.",
        })
    }
}

/// Where a plugin is. A program next to Mint is written down with an address that stays the same, and only the program
/// itself, while it runs, knows what is there.
#[derive(Clone, Debug)]
pub(super) struct Place { pub url: Url, pub private: bool, pub program: Option<mint_plugin::Plugin> }

/// A song on its way to Mint.
pub(super) enum Song { Web(reqwest::Response), Program(Audio) }

impl Song {
    pub fn size(&self) -> Option<u64> {
        match self { Self::Web(answer) => answer.content_length(), Self::Program(audio) => audio.size() }
    }

    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Trouble> {
        match self {
            Self::Web(answer) => answer.chunk().await.ok(),
            Self::Program(audio) => audio.chunk().await.ok(),
        }.ok_or_else(|| Trouble::new("The download broke off."))
    }
}

pub(super) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => {
            let part = ip.segments();
            if let Some(ip) = ip.to_ipv4_mapped() { return public_v4(ip); }
            // Only ordinary addresses, without those that stand for an IPv4 one or for an example.
            (part[0] & 0xe000) == 0x2000 && part[0] != 0x2002 && !(part[0] == 0x2001 && (part[1] < 0x0200 || part[1] == 0x0db8))
        }
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_documentation() || ip.is_multicast()
        || a == 0 || a >= 240 || (a == 100 && (64..128).contains(&b)) || (a == 198 && (b == 18 || b == 19)) || (a, b, c) == (192, 0, 0))
}

/// Finds only public addresses, also when a name that was public a moment ago now points elsewhere.
struct PublicNames;

impl dns::Resolve for PublicNames {
    fn resolve(&self, name: dns::Name) -> dns::Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|at| public(at.ip())).collect();
            if found.is_empty() { return Err("not a public address".into()); }
            Ok(Box::new(found.into_iter()) as dns::Addrs)
        })
    }
}

/// A web address Mint may open for anybody's plugin.
fn open_to_all(url: &Url) -> bool {
    url.scheme() == "https" && match url.host() {
        Some(Host::Ipv4(ip)) => public(ip.into()),
        Some(Host::Ipv6(ip)) => public(ip.into()),
        Some(Host::Domain(_)) => true,
        None => false,
    }
}

fn clients() -> Option<&'static (reqwest::Client, reqwest::Client)> {
    static CLIENTS: OnceLock<Option<(reqwest::Client, reqwest::Client)>> = OnceLock::new();
    CLIENTS.get_or_init(|| {
        let base = || reqwest::Client::builder().no_proxy().user_agent(lyrics_provider::USER_AGENT)
            .connect_timeout(Duration::from_secs(6)).read_timeout(Duration::from_secs(30)).pool_idle_timeout(IDLE);
        let follow = redirect::Policy::custom(|attempt| {
            if attempt.previous().len() > REDIRECTS { attempt.error("too many redirects") }
            else if open_to_all(attempt.url()) { attempt.follow() }
            else { attempt.error("not a public https address") }
        });
        let open = base().redirect(follow).dns_resolver(Arc::new(PublicNames)).build().ok()?;
        Some((open, base().redirect(redirect::Policy::none()).build().ok()?))
    }).as_ref()
}

/// What a plugin has at one of its own short addresses, if it is a program that runs.
fn own<'a>(place: &'a Place, url: &Url) -> Result<Option<&'a mint_plugin::Plugin>, Trouble> {
    if !mint_plugin::Plugin::owns(url) { return Ok(None); }
    place.program.as_ref().map(Some).ok_or_else(|| Trouble::new("It isn’t running."))
}

async fn open(place: &Place, url: Url) -> Result<reqwest::Response, Trouble> {
    let own = place.private && url.origin() == place.url.origin();
    if !own && !open_to_all(&url) {
        return Err(Trouble::new("It pointed at an address that isn’t a public https one."));
    }
    let (open, near) = clients().ok_or_else(|| Trouble::new("Mint couldn’t open web addresses."))?;
    let client = if own { near } else { open };
    // A connection that the plugin closed just as Mint used it fails at once; one more try on a new one costs nothing,
    // as only Mint's reads come this way.
    let answer = match client.get(url.clone()).send().await {
        Err(reason) if !reason.is_timeout() && !reason.is_redirect() => client.get(url).send().await,
        sent => sent,
    }.map_err(|reason| Trouble::new(if reason.is_timeout() { "It took too long to answer." } else { "It couldn’t be reached." }))?;
    match answer.status() {
        status if status.is_success() => Ok(answer),
        StatusCode::NOT_FOUND => Err(Trouble::Missing),
        status => Err(Trouble::new(format!("It answered with {}.", status.as_u16()))),
    }
}

async fn body(place: &Place, url: Url, limit: usize) -> Result<Vec<u8>, Trouble> {
    if let Some(program) = own(place, &url)? { return Ok(program.fetch(&url, limit).await?); }
    let work = async {
        let mut answer = open(place, url).await?;
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(|_| Trouble::new("Its answer broke off."))? {
            if body.len() + chunk.len() > limit { return Err(Trouble::new("Its answer is too large.")); }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    };
    timeout(Duration::from_secs(15), work).await.unwrap_or_else(|_| Err(Trouble::new("It took too long to answer.")))
}

pub(super) async fn answer(place: &Place, url: Url) -> Result<Vec<u8>, Trouble> {
    let body = body(place, url, MAX_ANSWER).await?;
    serde_json::from_slice::<serde::de::IgnoredAny>(&body).map_err(|_| Trouble::new("Its answer isn’t JSON."))?;
    Ok(body)
}

pub(super) async fn picture(place: &Place, url: Url) -> Result<Vec<u8>, Trouble> { body(place, url, MAX_PICTURE).await }

pub(super) async fn song(place: &Place, url: Url) -> Result<Song, Trouble> {
    Ok(match own(place, &url)? {
        Some(program) => Song::Program(program.audio(&url).await?),
        None => Song::Web(open(place, url).await?),
    })
}

/// What an administrator typed, as the address of a `manifest.json`, and whether it is on the owner's own network.
pub(super) async fn home(typed: &str) -> Result<Place, Trouble> {
    let typed = typed.trim();
    let wrong = || Trouble::new("Enter the web address of a plugin, such as https://music.example/manifest.json.");
    if typed.len() > 2000 { return Err(wrong()); }
    let typed = if typed.contains("://") { typed.to_owned() } else { format!("https://{typed}") };
    let mut url = Url::parse(&typed).map_err(|_| wrong())?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() { return Err(wrong()); }
    if !url.path().ends_with("/manifest.json") {
        let path = format!("{}/manifest.json", url.path().trim_end_matches('/'));
        url.set_path(&path);
    }
    url.set_query(None);
    url.set_fragment(None);
    let port = url.port_or_known_default().ok_or_else(wrong)?;
    let found: Vec<IpAddr> = match url.host().ok_or_else(wrong)? {
        Host::Ipv4(ip) => vec![ip.into()],
        Host::Ipv6(ip) => vec![Ipv6Addr::into(ip)],
        Host::Domain(name) => timeout(Duration::from_secs(6), tokio::net::lookup_host((name.to_owned(), port))).await
            .ok().and_then(Result::ok).map(|found| found.map(|at| at.ip()).collect()).unwrap_or_default(),
    };
    if found.is_empty() { return Err(Trouble::new("That address doesn’t exist.")); }
    let private = !found.iter().any(|ip| public(*ip));
    if !private && url.scheme() != "https" { return Err(Trouble::new("A plugin on the internet needs an https address.")); }
    Ok(Place { url, private, program: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

    async fn request(socket: &mut tokio::net::TcpStream) -> bool {
        let mut seen = Vec::new();
        let mut buffer = [0u8; 1024];
        while !seen.windows(4).any(|end| end == b"\r\n\r\n") {
            match socket.read(&mut buffer).await { Ok(0) | Err(_) => return false, Ok(read) => seen.extend_from_slice(&buffer[..read]) }
        }
        true
    }

    async fn reply(socket: &mut tokio::net::TcpStream) {
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}").await;
    }

    /// A plugin that closes a kept connection just as Mint asks on it again: the question goes once more, on a new one.
    #[tokio::test]
    async fn a_connection_closed_under_a_question_is_tried_once_more() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            assert!(request(&mut first).await);
            reply(&mut first).await;
            // The second question comes on the same connection, which then closes without an answer.
            assert!(request(&mut first).await);
            drop(first);
            let (mut second, _) = listener.accept().await.unwrap();
            assert!(request(&mut second).await);
            reply(&mut second).await;
        });
        let place = Place { url: Url::parse(&format!("http://{at}/manifest.json")).unwrap(), private: true, program: None };
        for path in ["one.json", "two.json"] {
            let body = answer(&place, place.url.join(path).unwrap()).await;
            assert_eq!(body.as_deref(), Ok(&b"{}"[..]), "{path}");
        }
        timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    }
}

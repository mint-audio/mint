//! What Stem publishes about itself, and whether a token is really Stem's, for this Mint, and still good. Any other
//! server that speaks OpenID Connect the same way does as well: discovery, a code with PKCE, RS256.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure};
use axum::http::StatusCode;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{Client, RequestBuilder};
use rsa::{
    pkcs1v15::{Signature, VerifyingKey},
    signature::Verifier,
    traits::PublicKeyParts,
    BigUint, RsaPublicKey,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use url::Url;

use super::Settings;

/// Clocks of two computers are never quite the same.
const LEEWAY: i64 = 30;
/// Keys and addresses are looked up again after this.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// Without an answer, what is known stays good for this long.
const STALE: Duration = Duration::from_secs(24 * 3600);
/// Made-up keys in made-up tokens ask no more often than this.
const PAUSE: Duration = Duration::from_secs(10);
const LONGEST: usize = 256 << 10;
const LOGOUT: &str = "http://schemas.openid.net/event/backchannel-logout";

/// Why it didn't work. The sentences are for Mint's log, and hold no token, code or secret.
#[derive(Debug)]
pub(super) enum Trouble {
    Unreachable(anyhow::Error),
    Wrong(anyhow::Error),
    /// `invalid_grant`: a code or a sign-in that is over.
    Over,
}
type Result<T> = std::result::Result<T, Trouble>;

fn wrong(why: &'static str) -> Trouble {
    Trouble::Wrong(anyhow!(why))
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(why) => write!(f, "Stem can't be reached: {why:#}"),
            Self::Wrong(why) => write!(f, "{why:#}"),
            Self::Over => f.write_str("Stem says that this sign-in is over"),
        }
    }
}

#[derive(Clone, Deserialize)]
pub(super) struct About {
    issuer: String,
    pub authorization_endpoint: Url,
    token_endpoint: Url,
    jwks_uri: Url,
    #[serde(default)]
    pub authorization_response_iss_parameter_supported: bool,
}

#[derive(Default)]
struct Known {
    about: Option<About>,
    keys: Vec<(String, RsaPublicKey)>,
    /// When both were last fetched, and when that was last tried.
    at: Option<Instant>,
    tried: Option<Instant>,
}

/// Who signed in, as the ID token says.
#[derive(Clone, Debug, Default, Deserialize)]
pub(super) struct Person {
    pub sub: String,
    pub sid: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub groups: Vec<String>,
    /// When they last proved who they are.
    pub auth_time: Option<i64>,
    pub iat: i64,
    /// From beside the ID token.
    #[serde(skip)]
    pub refresh: Option<String>,
}

/// A session there is over, or, without `sid`, everything of a person.
#[derive(Debug, Deserialize)]
pub(super) struct Ended {
    pub sub: Option<String>,
    pub sid: Option<String>,
    pub jti: String,
    pub iat: i64,
}

pub(super) struct Provider {
    pub settings: Settings,
    http: Client,
    /// Locked while asking, so that many at once ask once.
    known: Mutex<Known>,
}

impl Provider {
    pub fn new(settings: Settings) -> anyhow::Result<Self> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self { settings, http, known: Mutex::default() })
    }

    async fn ask<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let away = |error: reqwest::Error| Trouble::Unreachable(error.without_url().into());
        let mut answer = request.header("accept", "application/json").send().await.map_err(away)?;
        let status = answer.status();
        let mut body = Vec::new();
        while let Some(piece) = answer.chunk().await.map_err(away)? {
            body.extend_from_slice(&piece);
            if body.len() > LONGEST {
                return Err(wrong("Stem's answer is too long"));
            }
        }
        if status.is_success() {
            return serde_json::from_slice(&body).map_err(|_| wrong("Stem's answer makes no sense"));
        }
        // OAuth's own word. The rest of the answer could hold anything, and doesn't belong into a log.
        let word = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|body| Some(body["error"].as_str()?.chars().filter(char::is_ascii_graphic).take(60).collect::<String>()));
        match word.as_deref() {
            Some("invalid_grant") => Err(Trouble::Over),
            Some(word) if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS => {
                Err(Trouble::Wrong(anyhow!("Stem refused with {word}")))
            }
            _ => Err(Trouble::Unreachable(anyhow!("it answered {status}"))),
        }
    }

    async fn look(&self) -> Result<(About, Vec<(String, RsaPublicKey)>)> {
        let issuer = &self.settings.issuer;
        let address = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
        let about: About = self.ask(self.http.get(address)).await?;
        if about.issuer != *issuer {
            let named: String = about.issuer.chars().take(200).collect();
            return Err(Trouble::Wrong(anyhow!("the Stem at MINT_STEM_ISSUER calls itself {named:?}. Use exactly that")));
        }
        let own = Url::parse(&about.issuer).map(|url| url.origin()).map_err(|_| wrong("this isn't the address of a Stem"))?;
        // Our secret goes to Stem and nowhere else.
        if [&about.authorization_endpoint, &about.token_endpoint, &about.jwks_uri].into_iter().any(|url| url.origin() != own) {
            return Err(wrong("this Stem names an address that isn't its own"));
        }
        #[derive(Deserialize)]
        struct List {
            keys: Vec<Value>,
        }
        let list: List = self.ask(self.http.get(about.jwks_uri.clone())).await?;
        Ok((about, list.keys.iter().filter_map(read_key).collect()))
    }

    /// Renews what is known if it is old, or if `kid` isn't in it.
    async fn known(&self, kid: Option<&str>) -> Result<(About, Option<RsaPublicKey>)> {
        let mut known = self.known.lock().await;
        let find = |known: &Known| {
            let key = kid.and_then(|kid| known.keys.iter().find(|(name, _)| name == kid)).map(|(_, key)| key.clone());
            known.about.clone().map(|about| (about, key))
        };
        let age = known.at.map_or(Duration::MAX, |at| at.elapsed());
        match find(&known) {
            Some(found) if age < FRESH && (kid.is_none() || found.1.is_some()) => return Ok(found),
            Some(found) if age < STALE && known.tried.is_some_and(|tried| tried.elapsed() < PAUSE) => return Ok(found),
            _ => {}
        }
        known.tried = Some(Instant::now());
        match self.look().await {
            // The whole list anew: a key that is gone is one that Stem doesn't trust any more.
            Ok((about, keys)) => *known = Known { about: Some(about), keys, at: Some(Instant::now()), tried: known.tried },
            Err(trouble) if known.about.is_none() || age >= STALE => return Err(trouble),
            Err(trouble) => eprintln!("stem: {trouble}"),
        }
        find(&known).ok_or_else(|| wrong("Stem said nothing about itself"))
    }

    pub async fn about(&self) -> Result<About> {
        Ok(self.known(None).await?.0)
    }

    /// The claims of a token of this kind that Stem signed for this Mint.
    async fn verify(&self, token: &str, kind: &str) -> Result<Value> {
        #[derive(Deserialize)]
        struct Head {
            alg: String,
            #[serde(default)]
            typ: String,
            kid: String,
            crit: Option<Value>,
        }
        const BROKEN: &str = "this isn't a token of Stem";
        let unpack = |part: &str| URL_SAFE_NO_PAD.decode(part).map_err(|_| wrong(BROKEN));
        let (signed, signature) = token.rsplit_once('.').filter(|_| token.len() < 16 << 10).ok_or_else(|| wrong(BROKEN))?;
        let (head, body) = signed.split_once('.').ok_or_else(|| wrong(BROKEN))?;
        let head: Head = serde_json::from_slice(&unpack(head)?).map_err(|_| wrong(BROKEN))?;
        if head.alg != "RS256" || head.crit.is_some() {
            return Err(wrong("the token is signed in a way that Stem doesn't use"));
        }
        let given = head.typ.to_ascii_lowercase();
        if given.strip_prefix("application/").unwrap_or(&given) != kind {
            return Err(wrong("this is another kind of token"));
        }
        let (_, key) = self.known(Some(&head.kid)).await?;
        let key = key.ok_or_else(|| wrong("the token is signed with a key that Stem doesn't have"))?;
        let signature = Signature::try_from(unpack(signature)?.as_slice()).map_err(|_| wrong(BROKEN))?;
        VerifyingKey::<Sha256>::new(key).verify(signed.as_bytes(), &signature).map_err(|_| wrong("Stem didn't sign this token"))?;
        let claims: Value = serde_json::from_slice(&unpack(body)?).map_err(|_| wrong(BROKEN))?;
        self.good(&claims).map_err(Trouble::Wrong)?;
        Ok(claims)
    }

    fn good(&self, claims: &Value) -> anyhow::Result<()> {
        let now = chrono::Utc::now().timestamp();
        let id = self.settings.client_id.as_str();
        ensure!(claims["iss"].as_str() == Some(&self.settings.issuer), "the token is from somebody else");
        let several = match &claims["aud"] {
            Value::String(one) => {
                ensure!(one == id, "the token is for another app");
                false
            }
            Value::Array(all) => {
                ensure!(all.iter().any(|one| one.as_str() == Some(id)), "the token is for another app");
                all.len() > 1
            }
            _ => bail!("the token is for nobody"),
        };
        ensure!(if claims["azp"].is_null() { !several } else { claims["azp"].as_str() == Some(id) }, "the token was made for another app");
        ensure!(claims["exp"].as_i64().is_some_and(|end| end > now - LEEWAY), "the token's time is over");
        ensure!(claims["iat"].as_i64().is_some_and(|made| made <= now + LEEWAY), "the token is from the future");
        ensure!(claims["nbf"].as_i64().is_none_or(|from| from <= now + LEEWAY), "the token is from the future");
        Ok(())
    }

    async fn tokens(&self, form: &[(&str, &str)], nonce: Option<&str>) -> Result<Person> {
        #[derive(Deserialize)]
        struct Tokens {
            access_token: String,
            id_token: String,
            refresh_token: Option<String>,
        }
        let about = self.about().await?;
        // RFC 6749: both are encoded like in a form before they go into Basic.
        let encoded = |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
        let request = self
            .http
            .post(about.token_endpoint)
            .basic_auth(encoded(&self.settings.client_id), Some(encoded(&self.settings.secret)))
            .form(form);
        let tokens: Tokens = self.ask(request).await?;
        let claims = self.verify(&tokens.id_token, "jwt").await?;
        if nonce.is_some_and(|nonce| claims["nonce"].as_str() != Some(nonce)) {
            return Err(wrong("the ID token belongs to another sign-in"));
        }
        let hash = URL_SAFE_NO_PAD.encode(&Sha256::digest(&tokens.access_token)[..16]);
        if claims["at_hash"].as_str().is_some_and(|given| given != hash) || !claims["events"].is_null() {
            return Err(wrong("the ID token doesn't belong to this sign-in"));
        }
        let mut person: Person = serde_json::from_value(claims).map_err(|_| wrong("the ID token doesn't say who it is"))?;
        if person.sub.is_empty() || person.sub.len() > 255 {
            return Err(wrong("the ID token doesn't say who it is"));
        }
        person.refresh = tokens.refresh_token;
        Ok(person)
    }

    /// Who came back with this code.
    pub async fn exchange(&self, code: &str, back: &str, verifier: &str, nonce: &str) -> Result<Person> {
        let form = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", back), ("code_verifier", verifier)];
        self.tokens(&form, Some(nonce)).await
    }

    /// The person as Stem knows them now, and the next refresh token: each works once.
    pub async fn refresh(&self, token: &str, sub: &str) -> Result<Person> {
        let person = self.tokens(&[("grant_type", "refresh_token"), ("refresh_token", token)], None).await?;
        match person.sub == sub {
            true => Ok(person),
            false => Err(wrong("the tokens are somebody else's")),
        }
    }

    pub async fn ended(&self, token: &str) -> Result<Ended> {
        let claims = self.verify(token, "logout+jwt").await?;
        let not = || wrong("this isn't a logout token");
        if !claims["events"][LOGOUT].is_object() || !claims["nonce"].is_null() {
            return Err(not());
        }
        let ended: Ended = serde_json::from_value(claims).map_err(|_| not())?;
        let old = ended.iat < chrono::Utc::now().timestamp() - 300;
        if ended.jti.is_empty() || old || (ended.sub.is_none() && ended.sid.is_none()) {
            return Err(not());
        }
        Ok(ended)
    }
}

fn read_key(key: &Value) -> Option<(String, RsaPublicKey)> {
    let text = |name: &str| key[name].as_str();
    if text("kty") != Some("RSA") || !matches!(text("use"), None | Some("sig")) || !matches!(text("alg"), None | Some("RS256")) {
        return None;
    }
    let number = |name: &str| Some(BigUint::from_bytes_be(&URL_SAFE_NO_PAD.decode(text(name)?).ok()?));
    let public = RsaPublicKey::new(number("n")?, number("e")?).ok().filter(|key| key.size() >= 256)?;
    Some((text("kid")?.to_string(), public))
}

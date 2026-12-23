# Sign in with Mint

Your Mint can sign people in to other apps, like "Sign in with Google" does. It is an OAuth 2 and OpenID Connect provider, so most software only needs three values: the discovery address, a client ID and a client secret.

For the other way around, coming into Mint with an account from another server, see [Sign in with Stem](stem.md).

## Set it up

1. In Mint, open **Settings → Apps & API → New app**.
2. Give it a name and the address people return to after signing in. The other software usually shows this as "redirect URI" or "callback URL".
3. Leave **It runs on a server** on if the app can keep a secret. Turn it off for phone, desktop and browser-only apps.
4. Copy the client ID and secret into the other software. The secret is shown once.

| Setting | Value |
| --- | --- |
| Discovery address | `https://<your-mint>/.well-known/openid-configuration` |
| Issuer | `https://<your-mint>` |
| Scopes | `openid profile email` |

People who open the app are sent to Mint, sign in if they aren't already, see what the app asks for, and go back once they allow it.

## Scopes

| Scope | Gives the app |
| --- | --- |
| `openid` | Who the member is (a stable ID in `sub`) and an ID token |
| `profile` | Their name |
| `email` | Their email address |
| `groups` | `["admin"]` or `["member"]`, for software that maps groups to roles |
| `library.read` | Everything `GET` in the [developer API](developer-api.md) and the read-only [MCP](mcp.md) tools |
| `library.write` | Changes too: playlists, likes, requests, devices |
| `offline_access` | Accepted for compatibility; every app gets a refresh token |

An app that names no scopes is treated as asking for `library.read library.write`. MCP clients do this.

**An app never gets administrator rights**, even when an administrator signs in to it. `groups` only tells the app who they are. It opens nothing in Mint.

`email_verified` is always `false`, because Mint never sends mail to check addresses. Match accounts by `sub`, not by email. Software that insists on a verified address needs its own setting for that.

## Write your own

Send the member here, with a fresh random `state` and a PKCE challenge:

```
https://<your-mint>/oauth/authorize
  ?response_type=code
  &client_id=mint-app-…
  &redirect_uri=https://app.example/callback
  &scope=openid%20profile%20library.read
  &state=…
  &code_challenge=…            BASE64URL(SHA256(verifier)), no padding
  &code_challenge_method=S256
```

Mint returns them to `redirect_uri` with `code`, `state` and `iss`, or with `error`. Check that `state` is yours, then trade the code within five minutes:

```sh
curl https://<your-mint>/oauth/token \
  -d grant_type=authorization_code -d code=… -d code_verifier=… \
  -d redirect_uri=https://app.example/callback \
  -d client_id=mint-app-… -d client_secret=mnts_…
```

```json
{ "access_token": "mnto_…", "token_type": "Bearer", "expires_in": 3600, "refresh_token": "mntr_…", "scope": "openid profile library.read", "id_token": "…" }
```

Use the access token like any Mint token:

```sh
curl -H "Authorization: Bearer mnto_…" https://<your-mint>/api/v1/me/likes
```

After an hour, trade the refresh token with `grant_type=refresh_token`. Each refresh token works once and the answer holds the next one, so always save it. If a spent one shows up again more than 30 seconds later, Mint assumes it was stolen and ends all tokens of that connection.

### A button

```html
<a href="/login/mint" style="display:inline-flex;align-items:center;gap:10px;padding:12px 20px;border-radius:999px;background:#101312;color:#fff;font:600 15px system-ui;text-decoration:none">
  <img src="https://<your-mint>/assets/icon.svg" alt="" width="20" height="20"> Sign in with Mint
</a>
```

### Endpoints

| Address | For |
| --- | --- |
| `/oauth/authorize` | The page where a member agrees |
| `/oauth/token` | Codes and refresh tokens |
| `/oauth/userinfo` | The member's claims |
| `/oauth/revoke` | Ends the app's tokens (sign out) |
| `/oauth/jwks` | The key for checking ID tokens (RS256) |
| `/oauth/register` | Apps that register themselves (RFC 7591) |

All but the page can be called from any website.

## AI agents

MCP clients that support signing in need only the address `https://<your-mint>/mcp`. They find the rest, register themselves and open the page above. Such an app is marked as unchecked there, because nobody on your Mint added it.

## What keeps it safe

- Members always see the app's name, what it asks for and where they go next. There is no silent sign-in (`prompt=none` is refused).
- Return addresses must match exactly and use `https`, this computer, or an app's own scheme such as `com.example.app:/done`. Programs on this computer may use any port.
- Apps without a secret must use PKCE (S256 only). A code works once.
- Secrets, codes and tokens are stored as hashes.
- **Settings → Apps & API → Connected apps** ends an app's access right away. Deleting an app, or suspending a member, does too.

The issuer is the public address of your Mint (`PUBLIC_URL`, which the launcher sets). Changing it means updating every app.

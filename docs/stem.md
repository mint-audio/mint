# Sign in with Stem

Mint has accounts of its own and needs nothing else. If you also run Stem, a server that signs people in to several apps, they can come into Mint through it, and signing out there ends it here too. Everything else stays: passwords, phone and Windows apps, other music apps, and the AI apps connected to Mint.

This is the other way around from [Sign in with Mint](sign-in-with-mint.md), where Mint itself signs people in to other apps. Both can be on.

## Connect

Mint needs its public address first, one with `https://`: a [domain](install.md), a tunnel, or `server.public_url` in the settings. Then:

```sh
~/mint-server/bin/mint stem connect stem.example.org
~/mint-server/bin/mint restart
```

It shows a code. An administrator of Stem opens the page it names, on any device, and types it. Mint registers itself there and keeps what it gets. A new Mint asks for Stem's address during its setup, and an empty answer goes on without.

| | |
| --- | --- |
| `mint stem` | whether Mint is connected, with which Stem, and whether that answers. `mint doctor` says it too |
| `mint stem connect [ADDRESS]` | connects, renews the connection, or changes to another Stem after asking (`-y` answers yes) |
| `mint stem connect ADDRESS --client-id ID` | with an id and a secret that an administrator gave you. The secret is asked for, or read from standard input |
| `mint stem connect ADDRESS --client-id ID --register` | registers under another id than `mint`, for a second Mint at the same Stem |
| `mint stem disconnect` | forgets the connection here. Accounts stay |

Without encryption, Stem can only be on the same computer, and so must Mint be then (`http://localhost:…`). Scripts set `MINT_STEM_ADDRESS` to answer the question of the first `mint start`, with nothing for no; `mint start -y` asks nothing.

The secret is in `config/stem-secret.json`, which only you can read. It is not in backups, so connect again after moving to another computer. After Mint's address changes, connect again too.

### Another server that speaks OpenID Connect

Mint only uses what the standards describe, so another provider can work. Register this Mint there by hand, and give the server all three of these variables, or none. Mint's launcher sets them itself and ignores them in `mint.env`.

| Variable | |
| --- | --- |
| `MINT_STEM_ISSUER` | the provider's address, exactly as it calls itself |
| `MINT_STEM_CLIENT_ID` | the id of this Mint there |
| `MINT_STEM_CLIENT_SECRET` | its secret |

| To register | |
| --- | --- |
| Return address | `https://music.example.com/api/auth/stem/callback` |
| After signing out | `https://music.example.com/` |
| Back-channel logout | `https://music.example.com/api/auth/stem/logout` |
| Scopes | `openid profile email groups` |

It has to sign ID tokens with RS256 and allow PKCE and HTTP Basic for the secret, with all its addresses at the same origin as the issuer. Roles are read from the claim `groups`.

## Whose account is it?

Mint knows people from Stem by an id that never changes, never by their email: anybody could have typed your address there.

- **You have an account here.** Open **Settings → Account → Connect with Stem**, which asks for your password. Or choose **Continue with Stem** when you sign in: Mint asks whether you have an account, and connects it once you type its password.
- **You are new.** You need an invite, or an administrator lets you in, as with any new account. To let in everybody who can sign in to Mint at Stem, turn on **People from Stem may join** under **Admin portal → Members**. Name and email are taken over once.

An account made through Stem has no password. Choose one under **Settings → Account**, for apps that need it and for the day when Stem is away. **Disconnect** is there as well, once there is a password.

## Administrators

Whoever has the role `admin` for Mint at Stem is an administrator here for as long as they have it. Mint asks about that every few minutes, and only takes away what Stem gave: an administrator made in Mint stays one, and so does the last one. If Stem doesn't answer, nothing changes. Keep one administrator with a password.

## Signing out

| | |
| --- | --- |
| In Mint | leaves Mint only |
| At Stem | ends what began with that sign-in, here too |
| Suspended or deleted at Stem, or signed out everywhere | ends all their sessions here, on phones and in other music apps as well. An administrator by Stem's word is one again when they come back |
| Stem is away | nobody who is signed in notices, and passwords go on working |

Stem doesn't decide who has an account here. Somebody suspended there can still sign in with a password, and tokens and apps they connected under **Apps & API** go on, so suspend them under **Members** too.

## When you disconnect

Whoever has no password can't sign in any more after `mint stem disconnect`. Give them one with `mint reset-password EMAIL` or under **Members**. Accounts remember who they were, in case the same Stem comes back.

## When it doesn't work

| The page says | |
| --- | --- |
| It took too long, or began in another browser | Begin again. A way through Stem works once, for 30 minutes |
| It didn't work | Most often Mint's address changed, the secret was replaced, or the clocks of the two computers differ. `mint doctor` tells the first; then `mint stem connect` again |
| Stem doesn't answer | Mint's server can't reach it |
| Another account is connected with that person | Disconnect that one first |

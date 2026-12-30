# Plugins

Mint plays your own music. Plugins bring more from elsewhere: search results, albums, artists, playlists, shelves on Home, lyrics. Any number work side by side, and one that breaks only leaves out its own part. Some are a whole [feature](#plugins-that-are-a-feature) with pages of their own.

There are two kinds:

| | On the web | On the server |
| --- | --- | --- |
| What it is | a web service at some address | a program next to Mint |
| Who adds it | an administrator, in the browser | whoever can use the launcher on the server |
| What it learns | only what Mint asks it for | everything Mint can reach |

The first time somebody plays or keeps a song, Mint saves it with the other downloads. After that it is like any other: it can be mixed, sung along to, put in playlists and taken offline. It still says where it came from and, where the source gives one, its license. Songs stay when their plugin goes.

Only add plugins whose music you may copy. If you [sell memberships](billing.md), you also need the right to sell it.

## Free music, from the start

A new Mint installs the plugin **Free music**. It finds songs whose artists allow everybody to copy them: public domain and Creative Commons. While you [sell memberships](billing.md), it offers no new music that may not be used commercially; songs that people added before stay, and **Admin portal → More → Plans** counts them. It needs the internet once to be installed; without it Mint starts anyway and tries again later.

```sh
mint plugins remove free-music     # it never comes back by itself
mint plugins install free-music    # get it again, or on a Mint from before it existed
mint start --no-plugin             # the very first time: begin without it
```

Without any plugin Mint is simply a player for the music in your library.

## When several plugins have a song

Mint asks around before it fetches a song, and takes the source that suits best. An administrator says in **Admin portal → Plugins → Sources** what that means, such as the best quality or the quickest start, and in which order the sources come. Members can choose for themselves if you let them. [Self-hosting](self-hosting.md#where-songs-come-from) explains the choices, and how volunteers help with plugins of their own.

## When one plugin describes another's music

Some plugins have files but know little more than their names, such as one that plays the music in your own cloud storage. Others describe music: artists, albums, covers, lyrics, credits and radio, like Mint's catalog. Mint links the two, so that a song from the first shows as the same song of the second, with all of that, and an album from the first as that album instead of a folder name. Search, Home and stations then have each song once, whichever plugin has its file, and pages say where else it is and how good, such as "Lossless in CloudBox".

Mint links as strictly as it compares sources: the same title and version, artist and length, and the recording number where both know it. A file whose title doesn't say which print it is may be a remaster of the song, but never its mono, edit, radio, clean or another mix. An album counts most: most of a folder's songs have to be the album's, in the same order. A loose song only becomes a suggestion, because a single or a compilation has another cover. A file that is explicit never stands for a clean song. In doubt Mint links nothing, and the song stays as its plugin says.

Covers are shared the same way. Each side keeps its own cover; only where one has none, or only a placeholder, it shows the other's: an album the describing plugin has no cover for gets the one in the files' folder or the files themselves, and files without one get the described album's. Mint never swaps a cover that is there for a larger one. A song on an album that has a cover shows that album's cover, not its linked file's, and files in a folder that aren't linked to the album keep only their own. It writes down what both sides have when it links, asks a side in the background for a cover it doesn't know yet, and keeps the answer (also when that side doesn't answer, so it isn't asked again on every page), so pages never wait for it. Saved songs, and so the player, phones and the Windows app, get the cover the same way.

Mint does this in the background, with one question every six seconds at most and 600 a day to the plugin that describes, and looks again when either side changes. Nobody waits for it. It reads the start of a plugin's album shelf again after 20 minutes, so a new album is linked soon, also while members still see the list Mint keeps for a few hours.

Until an administrator chooses, Mint picks who describes a plugin. Mint's catalog describes one whose albums and songs often have no artist or cover (more than 1 in 20 of those Mint knows), or that asks for it in its manifest; one that has proper names and covers is described by nobody, so it doesn't spend the catalog's questions. A plugin that has files is never offered to describe another.

**Admin portal → Plugins → Sources → Linked music** shows each link and why, and which source describes each plugin: Mint's choice (it says which), Mint's catalog, another plugin that has albums and songs but no files, or nobody. Links of a plugin that is gone or switched off aren't listed; a line under the counts says how many there are, and they count again when it is back. **Undo** removes a link for good, and for an album also its songs; Mint never makes them again by itself. **Link by hand** searches the other source for you, and **Take** accepts what Mint only suggested. Songs people have saved keep their own names and covers: a link only adds what the other source says, and goes away with it, also a cover or lyrics it brought. Their artist line, **Go to artist** and radio lead to the artist of the song that describes them. An album linked by hand that only some files of a folder fit shows the album's songs, and the folder's other files under **Also in this folder**. Links count only while the same source still describes that plugin. If either plugin goes, nothing breaks. A song's license, and what [memberships](billing.md) count, always come from the plugin that has the file, also when its file came from another source than the one that listed it.

## Plugins on the web

**Admin portal → Plugins → Add a plugin**, then paste the address of its `manifest.json`. Mint shows what it brings before you say yes. From then on everybody here finds its music, in the browser and in the phone app.

<img src="screenshots/web-plugins.webp" alt="The Plugins page of the admin portal with Free music installed and the button that adds another plugin" width="80%">

Plugins on the server are listed there too. All of them can be switched off there, but those on the server are installed and removed in the launcher. A problem shows on the plugin's card, and a song that can't be fetched also appears on the Health page.

**Plugins** in the launcher's Settings (`plugins = false` under `[features]`, then `mint restart`) turns off all that bring music from a source of their own.

## Plugins that run on the server

The launcher runs each of these programs as a service of its own:

```sh
mint status              # shows each plugin beside the other services
mint logs free-music
mint restart free-music
```

A change of settings reaches a plugin together with Mint: after `mint restart` or `mint restart mintd`. If one stops working, the launcher starts it again, and music that is already on the server plays on. An update of Mint after which a plugin doesn't start any more goes back to the version before.

**Such a plugin is a program with the rights of Mint.** It can read and change everything Mint can: the music, the accounts, the keys, and whatever else the same user of the computer can reach. Mint makes sure that it comes from the maker you agreed to, but nobody checks what it does. Only add sources and install plugins from people you trust.

### Plugins that are a feature

A plugin on the server can add more than music: pages in the menu, a card on Home, a tab in now playing, entries in song menus, messages. They look like the rest of Mint in the browser, the phone app and the Windows app, in every theme.

- **Before you install one**, Mint lists what it adds, what it learns and what it may do, such as "Learns which songs members play. Never during a private session." An update that asks for more than that is never installed by itself; `mint plugins install` shows the new list and asks.
- **Members** see in **Settings** what it learns. Each can turn it off for themselves, switch its messages off, or have it forget them.
- **Administrators** find its settings, the programs it runs, its work at set times and what went wrong on its card under **Admin portal → Plugins**. The switch there turns it off for everybody.
- **What it knows about members** is a name of its own for each of them, different in every plugin, and their real name only if the list says so. It never gets addresses, passwords or the sign-in.
- **Its data** is in `data/plugins/<id>` and part of [backups](self-hosting.md#backups), up to 1 GB for each plugin; `mint backup` says what it left out. `mint plugins remove` keeps the folder, and Mint keeps its settings; delete the folder yourself if you don't need it any more. A plugin with the same id from another source never gets any of it.

Messages arrive while an app is open; otherwise they wait behind the bell. Installing one for the first time and removing it restart Mint, as with every plugin; updates don't.

### Plugins that connect Mint with other apps

A plugin on the server can also be a bridge: it hears what happens in Mint and does things here for members, such as pausing the music while a meeting goes on, making a playlist from a note, or saying in a chat that a favourite artist has something new. Mint doesn't have to be reachable from the internet for that.

- **Before you install one**, Mint says what it hears and what it can do, in sentences such as "Hears when: somebody made a playlist" and "Can: pause the music". An update that hears or does more waits until you agree.
- **It counts for everybody here.** An administrator can switch it off on its card under **Admin portal → Plugins**, which also says what it hears and does, and what is wrong.
- **What members listen to** it only hears of those who turned on **Show what I'm playing** in their settings, and never during a private session.
- **What it does for somebody** is what they could do themselves, with their own playlists on their own devices. It can only act for people whom Mint knows by an address that an administrator has seen, or by [Stem](stem.md).
- It gets names and email addresses of the people it hears of, so that the other app knows who is meant.

Everything there is to hear and do is in [Plugins that link Mint with other apps](link-plugins.md).

### Accounts

Some plugins can sign in somewhere, for example to show the music in an account of yours. The plugin does that itself, and says what the account is for and who gets to see what is in it:

```sh
mint plugins status            # every plugin with an account, and whether it works
mint plugins login demo        # what comes after the name goes to the plugin
mint plugins logout demo       # songs that Mint has saved stay
mint plugins account demo      # the same as status, for one plugin
```

The same is under **Accounts** in the launcher. **The account is the server's, not yours alone**: what a plugin finds with it can be found and played by everybody who uses this Mint.

### Sources

These plugins come from a source: an `https` address, or a folder on this computer, where somebody who makes plugins puts them. It is nothing but files, so any web server, network drive or USB stick will do. Mint knows the source of Free music from the start, with its key; it asks nothing there until you look or have the plugin.

```sh
mint source add https://plugins.example.org/    # shows what is there, and asks
mint plugins                                    # what is installed, and what the sources offer
mint plugins install demo                       # shows who made it and what it does, and asks
mint plugins install demo --version 1.1.0       # an older one that the source still has
mint plugins update                             # all of them now; or name one
mint plugins remove demo                        # its data, settings and sign-in stay
mint source                                     # the sources
mint source remove "Ada's plugins"              # plugins from it stay, without updates
```

`--yes` agrees to everything beforehand, also for `mint plugins update <id>` when a new version wants more. With `--json`, the commands print JSON and never ask, so another program can use them: without `--yes` they say what is missing.

The launcher has all of this under **Plugins** too. The browser doesn't, so somebody with a stolen administrator's password can't install programs.

- **Adding a source** shows its name and its key, as eight groups of letters and numbers. Compare them with what the maker tells you, over another way than the source itself. Mint remembers the key, and from then on accepts nothing from there that was signed with another one.
- **An address with a password** looks like `https://user:password@plugins.example.org/`. Run `mint source add` without an address and it asks for it, so the password stays out of your shell's history, and other users of this computer can't read it in the list of running programs. Mint keeps addresses in `config/plugin-sources.json`, readable only by its user, and shows them without password and path.
- **A new address** for a source you have: add it again from there. Mint recognizes the key, names the address it had and asks whether to use the new one instead.
- **Updates** follow **Auto update** in the launcher's Settings, like Mint's own: `notify` says that there is one, `apply` installs it in the quiet hour, `off` doesn't look. Each plugin is only updated from the source it was installed from.
- **A version that doesn't start** is undone: the one before runs again, and `mint status` and the [Health](health.md) page say why. Mint doesn't try that version again by itself. The same happens if the computer or the command stops in the middle of it.
- **An older version** that you choose with `--version` stays until a newer one is installed. With `apply` that is the next quiet hour, unless the newest has already failed here.
- **A source that is out of reach** changes nothing. After a week Health mentions it.

Before it unpacks anything, Mint checks the signature of the list, that the list isn't older than one it has seen, and the size and SHA-256 of the package. A package may hold only `plugin.json` and one program. `http` works only for `127.0.0.1` and `[::1]`, and nothing may lead from `https` to `http`.

[Backups](self-hosting.md#backups) hold the sources and the list of installed plugins, but not the programs. `mint restore` offers to install those that are missing, in the version you had if the source still has it. Sign-ins of plugins are in backups too, and come back with them.

## Writing one

A plugin is a small web service, or a program next to Mint. [Writing a plugin](writing-plugins.md) has the format, with examples.

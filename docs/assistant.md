# The assistant and the help

**Ask Mint** is an assistant on the web and in the phone app. It makes playlists, mixes, stations and themes, controls playback, answers questions about Mint, and for administrators works through reports, accounts and downloads. A Mint without an AI service shows nothing of it.

## Turning it on

```sh
mint assistant login     # choose OpenAI, OpenRouter, Ollama or another service, enter its key and a model
mint restart
mint assistant           # check that it still works
mint assistant logout    # disconnect it and delete the key
```

The launcher does the same under **Accounts**, key `a`. Any service with OpenAI's chat completions API works, if its model supports tools. The address, the model and the most messages a member may send a day are under `[assistant]` in `mint.toml`; the key is `MINT_ASSISTANT_KEY` in `mint.env`. With Ollama nothing leaves the computer.

What members write, their names and what the tools look up for them goes to that service. Passwords, session tokens and email addresses don't, except for an administrator who asks about accounts.

## How it works

Everything is in `services/mcp-rs`, which also serves `/mcp`:

- `agent.rs` runs the conversation. The model gets the same tools as [`/mcp`](mcp.md) and calls them in this process as the member, with a session that lasts for that call. So it can do exactly what the member can do, and every rule of the web app applies. The phone app has no admin controls, so there an administrator's assistant has none either.
- It starts with the 25 most useful tools and finds the rest with `find_tools`, which keeps each request small.
- A tool that deletes, and every change an administrator makes, waits for a yes. That yes comes from a button in the app, never from the model.
- Conversations are in `assistant_chats` and `assistant_messages`. A turn goes on when its page is closed. Each member keeps the newest 50.

| Route | What it does |
| --- | --- |
| `GET /api/assistant` | Whether there is one, and how many messages are left today |
| `POST /api/assistant/messages` | `{text, chat?, page?}` starts a turn and answers with the conversation |
| `GET /api/assistant/chats/{id}?seen=` | The conversation; waits up to 20 seconds for something newer than `seen` |
| `POST /api/assistant/chats/{id}/answer` | `{id, allow}` for a step that waits |
| `POST /api/assistant/chats/{id}/stop`, `DELETE /api/assistant/chats/{id}` | Stop the turn; delete the conversation |

`packages/client/src/assistant.ts` follows a conversation for both apps. The screens are `apps/web/src/browser/assistant.tsx` and `apps/mobile/src/features/help/assistant.tsx`.

## The help

`/support` in the browser and **Settings → Help** in the app show the same articles, and the assistant answers from them. They stay true in three ways (`help.rs`):

1. **With the code.** Articles are Markdown in `docs/help`, so a change to a feature and to its article belong in one commit. `needs: videos` hides an article, and `{{if videos}}…{{end}}` a sentence, where that feature is off.
2. **From the code.** What the assistant can do comes from its tools, and the list of settings from the launcher.
3. **From questions.** Searches without a result are counted, without who asked. **Admin portal → More → Help** lists them, and the assistant can draft the missing article. An administrator reads and publishes it. An article of the same name replaces Mint's own.

To add one, write `docs/help/my-article.md`, list it in `services/mcp-rs/src/help_list.rs` and run `cargo test` there; it checks every link.

Set **Support email** in the launcher (`server.support_email`) to show an address on the support page.

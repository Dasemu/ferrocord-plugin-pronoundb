# PronounDB for Ferrocord

A [Ferrocord](https://github.com/FerroApps/Ferrocord) plugin, inspired by Vencord's
PronounDB, that shows people's pronouns under their messages. The pronouns come
from [PronounDB](https://pronoundb.org), where people set them themselves.

Each author's message gets a small badge such as `he/they`, `she/her` or
`ask me my pronouns`; hovering it says "Pronouns from PronounDB". Authors with no
PronounDB entry get no badge.

Requires **Ferrocord 0.23.0 or newer**. The texts follow the app language
(English or Spanish).

## How it works

- When a message arrives, or a channel's history loads, the plugin looks up the
  authors it does not know yet. All unknown authors of a history page go in **one**
  request (`https://pronoundb.org/api/v2/lookup?platform=discord&ids=...`, up to 50
  ids per request; the rest follows in the next request). One request is in flight
  at a time.
- When the answer arrives, the waiting messages are decorated, including messages
  that were already on screen. Edited messages are badged again from the edit event.
- Answers are cached in the plugin's private storage: pronouns for 24 hours, "no
  pronouns" for 6 hours (so they are not asked again on every message), at most 600
  users. An expired entry is still shown while it is refreshed.
- If a request fails, those users are not asked again for a minute (five minutes
  after HTTP 429). There are no timers: the next message retries.

Badges are not persisted by the host (`decorate_persistent`): the cache above already
makes a restart cheap (history decorates from it with no request while entries are
fresh), and a persisted badge would keep showing old pronouns or an old format on
messages the plugin is not asked about again.

Only Discord user ids go to PronounDB (as you would see on any page of the site).
Message text, names and channels never leave the app.

## Special values

| PronounDB | Shown as |
|---|---|
| `he` / `she` / `they` / `it` alone | `he/him`, `she/her`, `they/them`, `it/its` |
| several, e.g. `he` + `they` | `he/they` |
| `any` | `any pronouns` |
| `ask` | `ask me my pronouns` |
| `avoid` | `avoid pronouns, use my name` |
| `other` | `other pronouns` |

In Spanish `he`, `she` and `they` are written `él`, `ella` and `elle` (`él/elle` in
a list), `it` stays `it/its`, and the special values read `cualquier pronombre`,
`pregúntame mis pronombres`, `evita pronombres, usa mi nombre` and `otros pronombres`.

A special value wins over listed pronouns. Only the `en` pronoun set is used when
there is one, otherwise the first locale that has any.

## Permissions

| Permission | Why |
|---|---|
| `read_messages` | to see who wrote a message (`message_create`, `message_update` and `history` events) |
| `decorations` | to show the badge |
| `storage` | to keep the cache between sessions |
| `network` | to ask PronounDB; the only host is `pronoundb.org` |

The plugin never sends messages, reads presence or touches the composer.

## Settings

| Setting | Default | |
|---|---|---|
| Enabled | on | Off stops all lookups and removes the badges. |
| Format | lowercase | `lowercase` (`he/him`) or `capitalized` (`He/Him`). |
| Show for my own messages | on | Also badge the messages you send. |

Changing a setting updates the messages already on screen.

## Install

1. Download `pronoundb-<version>.ferroplug` from the
   [Releases](../../releases) page (check it against the `.sha256`).
2. In Ferrocord: User Settings, Plugins, Install from file, or copy it into the
   plugins folder (see Ferrocord's `docs/plugins.md`). If your Ferrocord has a plugin
   catalog (Browse), you can install it from there instead.
3. Reload plugins and enable PronounDB. Ferrocord lists the permissions and the host
   before turning it on.

## Build

```sh
rustup target add wasm32-unknown-unknown
./build.sh          # dist/pronoundb-<version>.ferroplug + .sha256
cargo test          # host-side tests; also loads the built .wasm if present
```

## License

MIT. Not affiliated with PronounDB or Discord. Third-party Discord clients are
against Discord's Terms of Service; use at your own risk.

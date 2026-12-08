# Changelog

## 1.1.0

- Requires Ferrocord 0.23.0 or newer (uses the `message_update` author fields and
  `LoadInfo.locale`; older versions refuse the plugin).
- Edited messages are badged again: the plugin now listens to `message_update` and
  uses its `author_id` (also useful when an edit arrives for a message whose badge
  is missing). Edits the app has no copy of are skipped.
- Spanish support: the badge texts and the tooltip follow the app language. `he`,
  `she` and `they` read `él`, `ella` and `elle` (`él/elle` in lists); `it/its` and
  the other values are translated too ("pregúntame mis pronombres", ...).
- The tooltip is localised ("Pronombres de PronounDB").
- Persisted decorations were evaluated and deliberately not used (see README).

## 1.0.0

- First release: PronounDB badges under messages, batched lookups, cache with TTL
  in plugin storage, settings for enabled, format and own messages.

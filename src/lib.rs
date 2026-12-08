//! PronounDB for Ferrocord: shows people's pronouns, from PronounDB, as a
//! badge under their messages.
//!
//! Flow: a message (or a history page) arrives, its author is looked up in
//! the cache; unknown authors are queued and fetched in batches, one request
//! in flight at a time; when the answer arrives the waiting messages are
//! decorated. Decorations are per message, so each message is decorated by
//! its author's pronouns as soon as they are known (also for messages that
//! were already on screen when the answer comes back).
//!
//! The pure parts live in [`pronouns`] and [`cache`] (unit-tested on the
//! host); this file is the glue to the host calls.

use std::collections::{BTreeMap, VecDeque};

use ferrocord_plugin_sdk::abi::{self, SettingValue};
use ferrocord_plugin_sdk::prelude::*;

pub mod cache;
pub mod pronouns;

use cache::{Cache, Entry, KV_KEY, Lookup, Queue};
use pronouns::{Lang, Style};

/// Messages remembered so their badge can be refreshed (settings change)
/// and so a lookup answer can decorate them. Stays under the host's 256
/// calls per hook.
const RECENT_CAP: usize = 150;
/// Messages waiting for a lookup answer.
const PENDING_CAP: usize = 200;
/// After a failed request a user is not asked again for this long.
const RETRY_AFTER_MS: u64 = 60_000;
/// Same, after HTTP 429 (rate limited).
const RETRY_AFTER_RATE_LIMIT_MS: u64 = 5 * 60_000;
const FAILED_CAP: usize = 500;

/// The plugin's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opts {
    pub enabled: bool,
    pub style: Style,
    pub show_own: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            enabled: true,
            style: Style::Lowercase,
            show_own: true,
        }
    }
}

impl Opts {
    pub fn from_map(m: &BTreeMap<String, SettingValue>) -> Self {
        let mut o = Self::default();
        for (k, v) in m {
            o.apply(k, v);
        }
        o
    }

    pub fn apply(&mut self, key: &str, value: &SettingValue) {
        match (key, value) {
            ("enabled", SettingValue::Bool(b)) => self.enabled = *b,
            ("show_own", SettingValue::Bool(b)) => self.show_own = *b,
            ("format", SettingValue::Str(s)) => self.style = Style::parse(s),
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Seen {
    message: u64,
    author: u64,
    mine: bool,
}

struct InFlight {
    request_id: u64,
    ids: Vec<u64>,
}

pub struct PronounDb {
    opts: Opts,
    lang: Lang,
    cache: Cache,
    queue: Queue,
    in_flight: Option<InFlight>,
    /// Messages whose author is not known yet: `(message, author)`.
    pending: Vec<(u64, u64)>,
    recent: VecDeque<Seen>,
    /// Users whose last lookup failed: not asked again before this time.
    failed: BTreeMap<u64, u64>,
    clock: fn() -> u64,
}

impl Default for PronounDb {
    fn default() -> Self {
        Self {
            opts: Opts::default(),
            lang: Lang::default(),
            cache: Cache::default(),
            queue: Queue::default(),
            in_flight: None,
            pending: Vec::new(),
            recent: VecDeque::new(),
            failed: BTreeMap::new(),
            clock: host::now_ms,
        }
    }
}

fn badge(text: String, lang: Lang) -> Decoration {
    Decoration {
        kind: DecorationKind::Badge,
        text,
        tooltip: Some(lang.tooltip().into()),
    }
}

impl PronounDb {
    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn decorate(&self, message: u64, raw: Option<&str>) {
        let deco: Vec<Decoration> = raw
            .and_then(|r| pronouns::format(r, self.opts.style, self.lang))
            .map(|t| badge(t, self.lang))
            .into_iter()
            .collect();
        let _ = host::decorate(message, deco);
    }

    fn remember(&mut self, seen: Seen) {
        self.recent.retain(|s| s.message != seen.message);
        self.recent.push_back(seen);
        while self.recent.len() > RECENT_CAP {
            self.recent.pop_front();
        }
    }

    fn is_wanted(&self, s: &Seen) -> bool {
        self.opts.enabled && (!s.mine || self.opts.show_own)
    }

    /// Decorates `s` from the cache, or queues its author for a lookup.
    /// `clear` also sends an empty decoration for users without pronouns
    /// (to remove a badge drawn with other settings).
    fn resolve(&mut self, s: Seen, now: u64, clear: bool) {
        let (known, ask): (Option<Option<String>>, bool) = match self.cache.lookup(s.author, now) {
            Lookup::Fresh(v) => (Some(v.map(str::to_owned)), false),
            Lookup::Stale(v) => (Some(v.map(str::to_owned)), true),
            Lookup::Missing => (None, true),
        };
        if let Some(v) = &known
            && (clear || v.is_some())
        {
            self.decorate(s.message, v.as_deref());
        }
        let backing_off = self.failed.get(&s.author).is_some_and(|until| *until > now);
        let in_flight = self
            .in_flight
            .as_ref()
            .is_some_and(|f| f.ids.contains(&s.author));
        if ask && !backing_off {
            if known.is_none() {
                self.pending.push((s.message, s.author));
                if self.pending.len() > PENDING_CAP {
                    self.pending.remove(0);
                }
            }
            if !in_flight {
                self.queue.push(s.author);
            }
        }
    }

    fn handle_messages(&mut self, messages: &[MessageInfo]) {
        if !self.opts.enabled {
            return;
        }
        let now = self.now();
        for m in messages {
            let s = Seen {
                message: m.id,
                author: m.author_id,
                mine: m.mine,
            };
            if s.author == 0 || !self.is_wanted(&s) {
                continue;
            }
            self.remember(s);
            self.resolve(s, now, false);
        }
        self.pump(now);
    }

    /// Starts the next lookup if none is in flight.
    fn pump(&mut self, now: u64) {
        if self.in_flight.is_some() || !self.opts.enabled {
            return;
        }
        let cache = &self.cache;
        self.queue.retain(|id| !cache.is_fresh(*id, now));
        let ids = self.queue.take_batch();
        if ids.is_empty() {
            return;
        }
        let req = HttpRequest {
            method: "GET".into(),
            url: pronouns::lookup_url(&ids),
            headers: vec![("Accept".into(), "application/json".into())],
            body: Vec::new(),
        };
        match host::http_fetch(&req) {
            Ok(request_id) => self.in_flight = Some(InFlight { request_id, ids }),
            Err(_) => self.fail(&ids, now, RETRY_AFTER_MS),
        }
    }

    /// A lookup failed: those users wait before being asked again and
    /// their waiting messages stay undecorated.
    fn fail(&mut self, ids: &[u64], now: u64, wait: u64) {
        if self.failed.len() >= FAILED_CAP {
            self.failed.retain(|_, until| *until > now);
            if self.failed.len() >= FAILED_CAP {
                self.failed.clear();
            }
        }
        for id in ids {
            self.failed.insert(*id, now + wait);
        }
        self.pending.retain(|(_, author)| !ids.contains(author));
    }

    fn save_cache(&self) {
        if let Ok(bytes) = abi::encode(&self.cache.to_rows()) {
            let _ = host::kv_set(KV_KEY, &bytes);
        }
    }

    /// Re-applies the settings to the messages remembered so far.
    fn refresh_recent(&mut self) {
        let now = self.now();
        let recent: Vec<Seen> = self.recent.iter().copied().collect();
        self.pending.clear();
        for s in recent {
            if self.is_wanted(&s) {
                self.resolve(s, now, true);
            } else {
                let _ = host::decorate(s.message, Vec::new());
            }
        }
        self.pump(now);
    }
}

impl Plugin for PronounDb {
    fn load(&mut self, info: LoadInfo) {
        self.lang = Lang::parse(&info.locale);
        self.opts = Opts::from_map(&info.settings);
        if let Ok(Some(bytes)) = host::kv_get(KV_KEY)
            && let Ok(rows) = abi::decode::<Vec<(u64, u64, String)>>(&bytes)
        {
            self.cache = Cache::from_rows(rows);
        }
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::MessageCreate { message } => self.handle_messages(&[message]),
            Event::History { messages, .. } => self.handle_messages(&messages),
            // An edit: re-badge by the author the host now reports (absent
            // when the app did not have the message loaded: nothing to do,
            // the badge from the original message is still there).
            Event::MessageUpdate {
                id,
                author_id: Some(author_id),
                mine,
                ..
            } => self.handle_messages(&[MessageInfo {
                id,
                author_id,
                mine,
                ..Default::default()
            }]),
            _ => {}
        }
    }

    fn setting_changed(&mut self, key: String, value: SettingValue) {
        let before = self.opts;
        self.opts.apply(&key, &value);
        if self.opts != before {
            self.refresh_recent();
        }
    }

    fn http_response(&mut self, response: HttpResponse) {
        let Some(flight) = self
            .in_flight
            .take_if(|f| f.request_id == response.request_id)
        else {
            return;
        };
        let now = self.now();
        let parsed = if response.error.is_none() && response.status == 200 {
            pronouns::parse_response(&response.body, &flight.ids).ok()
        } else {
            None
        };
        let Some(rows) = parsed else {
            let wait = if response.status == 429 {
                RETRY_AFTER_RATE_LIMIT_MS
            } else {
                RETRY_AFTER_MS
            };
            self.fail(&flight.ids, now, wait);
            self.pump(now);
            return;
        };
        for (id, sets) in &rows {
            self.failed.remove(id);
            self.cache.insert(
                *id,
                Entry {
                    at: now,
                    sets: sets.clone(),
                },
            );
        }
        self.save_cache();
        let waiting = std::mem::take(&mut self.pending);
        for (message, author) in waiting {
            if !flight.ids.contains(&author) {
                self.pending.push((message, author));
                continue;
            }
            let raw = match self.cache.lookup(author, now) {
                Lookup::Fresh(v) | Lookup::Stale(v) => v.map(str::to_owned),
                Lookup::Missing => None,
            };
            if raw.is_some() {
                self.decorate(message, raw.as_deref());
            }
        }
        self.pump(now);
    }
}

register_plugin!(PronounDb);

#[cfg(test)]
mod tests {
    use super::*;
    use abi::{DecorateReq, HttpRequest as Req, op};
    use ferrocord_plugin_sdk::host::testing;

    fn plugin() -> PronounDb {
        PronounDb {
            clock: || 1_000_000,
            ..Default::default()
        }
    }

    fn msg(id: u64, author: u64, mine: bool) -> MessageInfo {
        MessageInfo {
            id,
            author_id: author,
            mine,
            ..Default::default()
        }
    }

    fn fetches() -> Vec<Req> {
        testing::take_calls()
            .into_iter()
            .filter(|(o, _)| *o == op::HTTP_FETCH)
            .map(|(_, b)| abi::decode(&b).unwrap())
            .collect()
    }

    fn decorations(calls: Vec<(i32, Vec<u8>)>) -> Vec<DecorateReq> {
        calls
            .into_iter()
            .filter(|(o, _)| *o == op::DECORATE)
            .map(|(_, b)| abi::decode(&b).unwrap())
            .collect()
    }

    fn answer(request_id: u64, body: &str) -> HttpResponse {
        HttpResponse {
            request_id,
            status: 200,
            body: body.as_bytes().to_vec(),
            error: None,
        }
    }

    fn start_fetch(p: &mut PronounDb, messages: Vec<MessageInfo>, request_id: u64) -> Req {
        testing::take_calls();
        testing::reply(Ok(abi::encode(&request_id).unwrap()));
        p.on_event(Event::History {
            channel_id: 1,
            messages,
        });
        let mut f = fetches();
        assert_eq!(f.len(), 1);
        f.remove(0)
    }

    #[test]
    fn history_batches_unknown_authors_in_one_request() {
        let mut p = plugin();
        let req = start_fetch(
            &mut p,
            vec![msg(1, 10, false), msg(2, 20, false), msg(3, 10, false)],
            7,
        );
        assert_eq!(req.method, "GET");
        assert!(req.url.ends_with("ids=10,20"), "{}", req.url);
        assert!(
            req.url
                .starts_with("https://pronoundb.org/api/v2/lookup?platform=discord")
        );
    }

    #[test]
    fn one_request_in_flight_then_the_rest() {
        let mut p = plugin();
        let first: Vec<_> = (1..=60).map(|i| msg(i, i + 100, false)).collect();
        let req = start_fetch(&mut p, first, 1);
        assert_eq!(req.url.rsplit('=').next().unwrap().split(',').count(), 50);
        // More messages while the request is in flight: no second request.
        testing::take_calls();
        p.on_event(Event::MessageCreate {
            message: msg(99, 999, false),
        });
        assert!(fetches().is_empty());
        // The answer triggers the next batch (the 10 leftovers + the new one).
        testing::reply(Ok(abi::encode(&2u64).unwrap()));
        p.http_response(answer(1, "{}"));
        let rest = fetches();
        assert_eq!(rest.len(), 1);
        assert_eq!(
            rest[0].url.rsplit('=').next().unwrap().split(',').count(),
            11
        );
    }

    #[test]
    fn answer_decorates_waiting_messages_and_caches() {
        let mut p = plugin();
        start_fetch(&mut p, vec![msg(1, 10, false), msg(2, 10, false)], 7);
        testing::take_calls();
        p.http_response(answer(7, r#"{"10": {"sets": {"en": ["he", "they"]}}}"#));
        let calls = testing::take_calls();
        assert!(calls.iter().any(|(o, _)| *o == op::KV_SET));
        let d = decorations(calls);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].message_id, 1);
        assert_eq!(d[0].decorations[0].text, "he/they");
        assert_eq!(d[0].decorations[0].kind, DecorationKind::Badge);
        assert_eq!(
            d[0].decorations[0].tooltip.as_deref(),
            Some(Lang::En.tooltip())
        );
        // A later message by the same author is decorated at once, no request.
        p.on_event(Event::MessageCreate {
            message: msg(3, 10, false),
        });
        let calls = testing::take_calls();
        assert!(!calls.iter().any(|(o, _)| *o == op::HTTP_FETCH));
        assert_eq!(decorations(calls)[0].decorations[0].text, "he/they");
    }

    #[test]
    fn users_without_pronouns_are_cached_and_not_asked_again() {
        let mut p = plugin();
        start_fetch(&mut p, vec![msg(1, 10, false)], 7);
        testing::take_calls();
        p.http_response(answer(7, "{}"));
        assert!(decorations(testing::take_calls()).is_empty());
        p.on_event(Event::MessageCreate {
            message: msg(2, 10, false),
        });
        assert!(testing::take_calls().is_empty());
    }

    #[test]
    fn own_messages_follow_the_setting() {
        let mut p = plugin();
        p.opts.show_own = false;
        testing::take_calls();
        p.on_event(Event::MessageCreate {
            message: msg(1, 10, true),
        });
        assert!(testing::take_calls().is_empty());
    }

    #[test]
    fn disabled_does_nothing() {
        let mut p = plugin();
        p.opts.enabled = false;
        testing::take_calls();
        p.on_event(Event::MessageCreate {
            message: msg(1, 10, false),
        });
        assert!(testing::take_calls().is_empty());
    }

    #[test]
    fn failure_backs_off_and_stale_entries_are_refetched() {
        let mut p = plugin();
        start_fetch(&mut p, vec![msg(1, 10, false)], 7);
        p.http_response(HttpResponse {
            request_id: 7,
            status: 500,
            ..Default::default()
        });
        testing::take_calls();
        p.on_event(Event::MessageCreate {
            message: msg(2, 10, false),
        });
        assert!(testing::take_calls().is_empty(), "backing off");
        // Later the user is asked again.
        p.clock = || 1_000_000 + RETRY_AFTER_MS + 1;
        testing::reply(Ok(abi::encode(&8u64).unwrap()));
        p.on_event(Event::MessageCreate {
            message: msg(3, 10, false),
        });
        assert_eq!(fetches().len(), 1);
    }

    #[test]
    fn stale_entry_is_shown_and_refreshed() {
        let mut p = plugin();
        p.cache.insert(
            10,
            Entry {
                at: 0,
                sets: Some("she".into()),
            },
        );
        p.clock = || cache::TTL_FOUND_MS + 5;
        testing::take_calls();
        testing::reply(Ok(abi::encode(&3u64).unwrap()));
        p.on_event(Event::MessageCreate {
            message: msg(1, 10, false),
        });
        let calls = testing::take_calls();
        assert!(calls.iter().any(|(o, _)| *o == op::HTTP_FETCH));
        assert_eq!(decorations(calls)[0].decorations[0].text, "she/her");
    }

    #[test]
    fn unrelated_response_is_ignored() {
        let mut p = plugin();
        start_fetch(&mut p, vec![msg(1, 10, false)], 7);
        testing::take_calls();
        p.http_response(answer(99, r#"{"10": {"sets": {"en": ["he"]}}}"#));
        assert!(testing::take_calls().is_empty());
    }

    #[test]
    fn format_change_redecorates_recent_messages() {
        let mut p = plugin();
        start_fetch(&mut p, vec![msg(1, 10, false)], 7);
        p.http_response(answer(7, r#"{"10": {"sets": {"en": ["he"]}}}"#));
        testing::take_calls();
        p.setting_changed("format".into(), SettingValue::Str("capitalized".into()));
        let d = decorations(testing::take_calls());
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].decorations[0].text, "He/Him");
        p.setting_changed("enabled".into(), SettingValue::Bool(false));
        let d = decorations(testing::take_calls());
        assert_eq!(d.len(), 1);
        assert!(d[0].decorations.is_empty());
    }

    #[test]
    fn edit_rebadges_by_the_reported_author() {
        let mut p = plugin();
        p.cache.insert(
            10,
            Entry {
                at: 1_000_000,
                sets: Some("she".into()),
            },
        );
        let update = |author_id, mine| Event::MessageUpdate {
            id: 5,
            channel_id: 1,
            content: Some("edited".into()),
            old_content: None,
            author_id,
            author_name: None,
            guild_id: None,
            mine,
        };
        testing::take_calls();
        p.on_event(update(Some(10), false));
        let d = decorations(testing::take_calls());
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].message_id, 5);
        assert_eq!(d[0].decorations[0].text, "she/her");
        // Unknown author (message not loaded): nothing happens.
        p.on_event(update(None, false));
        assert!(testing::take_calls().is_empty());
        // Own edit follows the "show for my own messages" setting.
        p.opts.show_own = false;
        p.on_event(update(Some(10), true));
        assert!(testing::take_calls().is_empty());
        // An edit of a message of an unknown author queues a lookup.
        p.opts.show_own = true;
        testing::reply(Ok(abi::encode(&4u64).unwrap()));
        p.on_event(update(Some(77), false));
        assert_eq!(fetches().len(), 1);
    }

    #[test]
    fn spanish_locale_localises_badge_and_tooltip() {
        let mut p = plugin();
        p.load(LoadInfo {
            locale: "es".into(),
            ..Default::default()
        });
        p.cache.insert(
            10,
            Entry {
                at: 1_000_000,
                sets: Some("he,they".into()),
            },
        );
        testing::take_calls();
        p.on_event(Event::MessageCreate {
            message: msg(1, 10, false),
        });
        let d = decorations(testing::take_calls());
        assert_eq!(d[0].decorations[0].text, "él/elle");
        assert_eq!(
            d[0].decorations[0].tooltip.as_deref(),
            Some("Pronombres de PronounDB")
        );
    }

    #[test]
    fn settings_parse_with_defaults() {
        let mut m = BTreeMap::new();
        m.insert("format".to_owned(), SettingValue::Str("capitalized".into()));
        m.insert("show_own".to_owned(), SettingValue::Bool(false));
        let o = Opts::from_map(&m);
        assert_eq!(
            o,
            Opts {
                enabled: true,
                style: Style::Capitalized,
                show_own: false
            }
        );
        assert_eq!(Opts::from_map(&BTreeMap::new()), Opts::default());
    }
}

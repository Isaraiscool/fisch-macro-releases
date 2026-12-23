// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Discord pings: which changes and catches are worth a message, what the message says, and a queue on a
//! thread of its own that posts to the user's webhook. The webhook address is a secret: it is never logged.
//! No message carries the player's name or the server's location.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::catchlog::{CatchRecord, FishInfo};
use crate::settings::Settings;
use crate::stats::format_runtime;
use crate::world::{NOTHING, WorldEvent};

/// The hosts a webhook address may be on.
const WEBHOOK_HOSTS: [&str; 6] = [
    "discord.com",
    "discordapp.com",
    "ptb.discord.com",
    "canary.discord.com",
    "ptb.discordapp.com",
    "canary.discordapp.com",
];
const SCHEME: &str = "https://";
const API_PREFIX: &str = "api/";
const WEBHOOKS_PREFIX: &str = "webhooks/";
/// What a log line shows in place of the webhook address.
const REDACTED: &str = "[webhook]";
/// What a message shows in place of the player's name, should a value ever hold it.
const PLAYER_REDACTED: &str = "[player]";
/// A name shorter than this is not searched for: Roblox names are at least 3 characters.
const PLAYER_NAME_MIN: usize = 3;
/// A catch with a mutation is rare from "1 in this many", whatever the user's own threshold is.
pub const MUTATION_RARE_CHANCE: u64 = 10_000;
/// Room for rounding when a percent is turned into "1 in N".
const ODDS_SLACK: f64 = 1e-9;
/// Requests are at least this far apart.
pub const REQUEST_GAP: Duration = Duration::from_secs(2);
/// A message is dropped after this many requests that did not deliver it.
pub const MAX_TRIES: u32 = 3;
/// The wait after a 429 that names none.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(5);
/// No wait a 429 asks for is honoured beyond this.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long Discord may take to answer a message it was sent.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// Messages waiting to be sent. One more is dropped.
const QUEUE_SIZE: usize = 20;
/// When the app closes, the queue gets this long to send what is left.
const CLOSE_WAIT: Duration = Duration::from_secs(5);
const SENDER_NAME: &str = "Lurebound";
const USER_AGENT: &str = "fisch-macro";
/// The embed's side line: white, as the app is black and white.
const EMBED_COLOR: u32 = 0xFF_FFFF;
/// Discord's limits for an embed.
const TITLE_MAX: usize = 256;
const DESCRIPTION_MAX: usize = 2000;
const FIELD_MAX: usize = 1024;
const USER_ID_DIGITS: std::ops::RangeInclusive<usize> = 15..=20;
const EMPTY_FIELD: &str = "-";

/// True for the address of a Discord webhook: https, a Discord host, and `/api/webhooks/<id>/<token>`.
pub fn is_webhook_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(SCHEME) else {
        return false;
    };
    let Some((host, path)) = rest.split_once('/') else {
        return false;
    };
    if !WEBHOOK_HOSTS.contains(&host) {
        return false;
    }
    let Some(path) = path.strip_prefix(API_PREFIX) else {
        return false;
    };
    let path = strip_api_version(path);
    let Some(path) = path.strip_prefix(WEBHOOKS_PREFIX) else {
        return false;
    };
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let Some((id, token)) = path.split_once('/') else {
        return false;
    };
    let is_token_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let is_query_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '=' | '&');
    !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) && !token.is_empty() && token.chars().all(is_token_char) && query.chars().all(is_query_char)
}

/// `v10/webhooks/...` without its version part. A path with no version is returned as it is.
fn strip_api_version(path: &str) -> &str {
    let Some((version, rest)) = path.split_once('/') else {
        return path;
    };
    let digits = version.strip_prefix('v').unwrap_or("");
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) { rest } else { path }
}

/// True for a Discord user id: digits only, of a length an id has.
pub fn is_user_id(text: &str) -> bool {
    USER_ID_DIGITS.contains(&text.len()) && text.chars().all(|c| c.is_ascii_digit())
}

/// `text` with the webhook address, and its token on its own, taken out. For anything that goes to a log.
pub fn redact(text: &str, url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return text.to_string();
    }
    let mut clean = text.replace(url, REDACTED);
    let path = url.split('?').next().unwrap_or(url);
    if let Some(token) = path.rsplit('/').next().filter(|token| !token.is_empty()) {
        clean = clean.replace(token, REDACTED);
    }
    clean
}

/// The "N" of "1 in N" for a chance as the game shows it: "0.77%" or "1/174,878". None when it is neither.
pub fn odds(chance: &str) -> Option<f64> {
    let text = chance.trim().trim_start_matches('<').trim();
    let number = |part: &str| part.trim().replace(',', "").parse::<f64>().ok().filter(|value| value.is_finite() && *value > 0.0);
    if let Some(percent) = text.strip_suffix('%') {
        return number(percent).filter(|percent| *percent <= 100.0).map(|percent| 100.0 / percent);
    }
    let (hits, tries) = text.split_once('/')?;
    Some(number(tries)? / number(hits)?)
}

/// Whether a catch is worth a ping: its chance is "1 in `threshold`" or rarer, or it has a mutation
/// and its chance is "1 in 10,000" or rarer. A catch with no readable chance never is.
pub fn is_rare(fish: &FishInfo, threshold: u64) -> bool {
    let Some(odds) = fish.chance.as_deref().and_then(odds) else {
        return false;
    };
    let at_least = |limit: u64| odds * (1.0 + ODDS_SLACK) >= limit as f64;
    at_least(threshold) || (fish.traits().next().is_some() && at_least(MUTATION_RARE_CHANCE))
}

/// The fish of a catch in a few words: "Shiny Big Trout, 2.5kg (1/60,000)". Unread parts are left out.
pub fn fish_label(fish: &FishInfo) -> String {
    let known = |field: &Option<String>| field.as_deref().map(str::trim).filter(|text| !text.is_empty()).map(str::to_string);
    let mut label = [known(&fish.mutation), known(&fish.name)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    if label.is_empty() {
        label.push_str("Unknown fish");
    }
    if let Some(weight) = known(&fish.weight) {
        label.push_str(&format!(", {weight}"));
    }
    if let Some(chance) = known(&fish.chance) {
        label.push_str(&format!(" ({chance})"));
    }
    label
}

/// One message: an embed, and whether the user is mentioned with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub title: String,
    pub description: String,
    pub fields: Vec<(String, String)>,
    pub mention: bool,
}

impl Message {
    /// The message with every one of `names` taken out of its texts. The player's name is not put into
    /// a message anywhere; this makes sure a value read from the game cannot carry it in either.
    pub fn without(self, names: &[String]) -> Message {
        let scrub = |text: String| {
            names.iter().filter(|name| name.chars().count() >= PLAYER_NAME_MIN).fold(text, |text, name| replace_ignoring_case(&text, name, PLAYER_REDACTED))
        };
        Message {
            title: scrub(self.title),
            description: scrub(self.description),
            fields: self.fields.into_iter().map(|(name, value)| (scrub(name), scrub(value))).collect(),
            mention: self.mention,
        }
    }
}

/// `text` with every occurrence of `needle` replaced, whatever its letter case. ASCII case only.
fn replace_ignoring_case(text: &str, needle: &str, with: &str) -> String {
    let (lower_text, lower_needle) = (text.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(found) = lower_text[from..].find(&lower_needle) {
        out.push_str(&text[from..from + found]);
        out.push_str(with);
        from += found + needle.len();
    }
    out.push_str(&text[from..]);
    out
}

fn shortened(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The JSON a webhook takes: one embed, and a mention of `user_id` when the message asks for one.
/// Nothing but that one user can be mentioned, whatever a text holds.
pub fn payload(message: &Message, user_id: &str) -> Value {
    let fields: Vec<Value> = message
        .fields
        .iter()
        .map(|(name, value)| {
            let value = if value.trim().is_empty() { EMPTY_FIELD } else { value.as_str() };
            json!({ "name": shortened(name, TITLE_MAX), "value": shortened(value, FIELD_MAX), "inline": true })
        })
        .collect();
    let embed = json!({
        "title": shortened(&message.title, TITLE_MAX),
        "description": shortened(&message.description, DESCRIPTION_MAX),
        "color": EMBED_COLOR,
        "fields": fields,
    });
    let mut body = json!({ "username": SENDER_NAME, "embeds": [embed], "allowed_mentions": { "parse": [] } });
    if message.mention && is_user_id(user_id) {
        body["content"] = json!(format!("<@{user_id}>"));
        body["allowed_mentions"] = json!({ "parse": [], "users": [user_id] });
    }
    body
}

/// The message for a change of the world, when the user's settings ask for one.
/// Hunts mention the user. Weather, time and season changes are logged only.
pub fn world_message(event: &WorldEvent, settings: &Settings) -> Option<Message> {
    match event {
        WorldEvent::SpawnStarted { name, at_attach } if settings.ping_hunts => {
            let (title, description) = if *at_attach {
                (format!("Hunt running: {name}"), "This hunt or migration was already in the server when the macro attached.")
            } else {
                (format!("Hunt started: {name}"), "A hunt or migration zone appeared in the server.")
            };
            Some(Message { title, description: description.into(), fields: Vec::new(), mention: true })
        }
        WorldEvent::SpawnEnded(name) if settings.ping_hunts => Some(Message {
            title: format!("Hunt ended: {name}"),
            description: "The hunt or migration zone is gone.".into(),
            fields: Vec::new(),
            mention: false,
        }),
        WorldEvent::Changed { field, from, to } if settings.ping_events && field.is_server_event() => {
            let title = if to == NOTHING { format!("{} ended: {from}", field.label()) } else { format!("{}: {to}", field.label()) };
            let fields = vec![("Before".to_string(), from.clone()), ("Now".to_string(), to.clone())];
            Some(Message { title, description: String::new(), fields, mention: false })
        }
        _ => None,
    }
}

/// The message for a catch, when it was caught, is rare by the user's threshold, and rare catches are pinged.
pub fn catch_message(record: &CatchRecord, settings: &Settings) -> Option<Message> {
    if !settings.ping_rare_catches || !record.success || !is_rare(&record.fish, settings.rare_chance) {
        return None;
    }
    let text = |field: &Option<String>| field.as_deref().map(str::trim).unwrap_or_default().to_string();
    let fish = &record.fish;
    let mut fields = vec![("Chance".to_string(), text(&fish.chance)), ("Weight".to_string(), text(&fish.weight))];
    if fish.traits().next().is_some() {
        fields.push(("Mutation".to_string(), text(&fish.mutation)));
    }
    if let Some(rod) = record.rod.as_deref().filter(|rod| !rod.trim().is_empty()) {
        fields.push(("Rod".to_string(), rod.to_string()));
    }
    let name = text(&fish.name);
    let title = format!("Rare catch: {}", if name.is_empty() { "Unknown fish" } else { &name });
    Some(Message { title, description: String::new(), fields, mention: true })
}

/// What a session summary says.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub runtime: Duration,
    pub caught: u32,
    pub lost: u32,
    pub per_hour: Option<f64>,
    /// The rarest catch, as `fish_label` writes it.
    pub rarest: Option<String>,
}

/// The message sent when the macro stops, when the user asks for it.
pub fn summary_message(summary: &Summary, settings: &Settings) -> Option<Message> {
    if !settings.ping_session_summary {
        return None;
    }
    let per_hour = summary.per_hour.map_or_else(|| EMPTY_FIELD.to_string(), |rate| format!("{rate:.0}"));
    let fields = vec![
        ("Runtime".to_string(), format_runtime(summary.runtime)),
        ("Caught".to_string(), summary.caught.to_string()),
        ("Lost".to_string(), summary.lost.to_string()),
        ("Per hour".to_string(), per_hour),
        ("Rarest fish".to_string(), summary.rarest.clone().unwrap_or_else(|| EMPTY_FIELD.to_string())),
    ];
    Some(Message { title: "Session summary".into(), description: "The macro stopped.".into(), fields, mention: false })
}

/// The message for a run that ended by itself, when the user asks for it. `again`: the wait until it starts again.
pub fn stopped_message(reason: &str, again: Option<Duration>, settings: &Settings) -> Option<Message> {
    let next = again.map_or("It stays off until you start it.".to_string(), |wait| format!("It starts again by itself in {} s.", wait.as_secs()));
    let description = format!("{reason}. {next}");
    settings.ping_stops.then(|| Message { title: "The macro stopped".into(), description, fields: Vec::new(), mention: true })
}

/// The message for a run that goes on without catching anything, when the user asks for it.
pub fn stalled_message(minutes: u64, paused: bool, settings: &Settings) -> Option<Message> {
    let why = if paused { "Roblox is not the window in front, so the macro waits." } else { "The macro runs, but no fish was caught." };
    let title = format!("Nothing caught for {minutes} minutes");
    settings.ping_stops.then(|| Message { title, description: why.into(), fields: Vec::new(), mention: true })
}

/// The message for a goal of the target fish.
pub fn target_message(fish: &str, count: u32) -> Message {
    Message { title: format!("{count} x {fish}"), description: "Caught this session.".into(), fields: Vec::new(), mention: true }
}

/// The message of the "Send test" button.
pub fn test_message() -> Message {
    Message {
        title: "Test message".into(),
        description: "The webhook works. Pings from fisch-macro arrive here.".into(),
        fields: Vec::new(),
        mention: true,
    }
}

/// What a request to the webhook came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Sent,
    /// HTTP 429: too many requests. Ask again after this long.
    RateLimited(Duration),
    /// The request failed in a way a later one may not: no network, a server error.
    Failed(String),
    /// Discord refused the message itself or the webhook. Asking again would change nothing.
    Refused(String),
}

/// Posts one JSON body to a webhook. Injected, so tests never touch the network.
pub trait Sender {
    fn send(&mut self, url: &str, body: &str) -> Reply;
}

/// The time and the waiting of the queue. Injected, so tests wait for nothing.
pub trait Clock {
    fn now(&self) -> Instant;
    fn sleep(&mut self, time: Duration);
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&mut self, time: Duration) {
        thread::sleep(time);
    }
}

/// How long a 429 asks to wait: `retry_after` seconds in the JSON body, else the Retry-After header,
/// else a default. Never longer than `MAX_RETRY_AFTER`.
pub fn retry_after(header: Option<&str>, body: &str) -> Duration {
    let from_body = serde_json::from_str::<Value>(body).ok().and_then(|json| json.get("retry_after").and_then(Value::as_f64));
    let from_header = || header.and_then(|text| text.trim().parse::<f64>().ok());
    let seconds = from_body.or_else(from_header).filter(|seconds| seconds.is_finite() && *seconds >= 0.0);
    // Capped before the conversion, which panics on a huge number.
    seconds.map_or(DEFAULT_RETRY_AFTER, |seconds| Duration::from_secs_f64(seconds.min(MAX_RETRY_AFTER.as_secs_f64())))
}

/// The real sender: one POST over HTTPS, never following a redirect to another address.
struct HttpSender {
    agent: ureq::Agent,
}

impl HttpSender {
    fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .timeout_recv_response(Some(ANSWER_TIMEOUT))
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .max_redirects(0)
            .build();
        Self { agent: ureq::Agent::new_with_config(config) }
    }
}

impl Sender for HttpSender {
    fn send(&mut self, url: &str, body: &str) -> Reply {
        let mut response = match self.agent.post(url).header("Content-Type", "application/json").send(body) {
            Ok(response) => response,
            // The whole message went out, so it most likely arrived: sending it again would ping twice.
            Err(ureq::Error::Timeout(ureq::Timeout::RecvResponse)) => return Reply::Refused("no answer in time, not sent again".into()),
            Err(error) => return Reply::Failed(redact(&error.to_string(), url)),
        };
        let status = response.status().as_u16();
        match status {
            200..=299 => Reply::Sent,
            429 => {
                let header = response.headers().get("retry-after").and_then(|value| value.to_str().ok()).map(str::to_string);
                let text = response.body_mut().read_to_string().unwrap_or_default();
                Reply::RateLimited(retry_after(header.as_deref(), &text))
            }
            400..=499 => Reply::Refused(format!("HTTP {status}")),
            _ => Reply::Failed(format!("HTTP {status}")),
        }
    }
}

/// One message on its way: where it goes and its JSON.
struct Job {
    url: String,
    body: String,
}

/// How a message left the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    Dropped(String),
}

/// Sends the queued messages one by one: requests at least `REQUEST_GAP` apart, a 429's wait honoured,
/// and a message given up after `MAX_TRIES` requests.
pub struct Courier<S: Sender, C: Clock> {
    sender: S,
    clock: C,
    last_request: Option<Instant>,
}

impl<S: Sender, C: Clock> Courier<S, C> {
    pub fn new(sender: S, clock: C) -> Self {
        Self { sender, clock, last_request: None }
    }

    /// Waits until a request may be made, then counts it as made.
    fn wait_for_turn(&mut self) {
        if let Some(last) = self.last_request {
            let since = self.clock.now().saturating_duration_since(last);
            if since < REQUEST_GAP {
                self.clock.sleep(REQUEST_GAP - since);
            }
        }
        self.last_request = Some(self.clock.now());
    }

    pub fn deliver(&mut self, url: &str, body: &str) -> Delivery {
        let mut reason = String::new();
        for _ in 0..MAX_TRIES {
            self.wait_for_turn();
            match self.sender.send(url, body) {
                Reply::Sent => return Delivery::Sent,
                Reply::Refused(why) => return Delivery::Dropped(why),
                Reply::RateLimited(wait) => {
                    reason = "rate limited".to_string();
                    self.clock.sleep(wait.min(MAX_RETRY_AFTER));
                }
                Reply::Failed(why) => reason = why,
            }
        }
        Delivery::Dropped(format!("{reason}, after {MAX_TRIES} tries"))
    }
}

/// Where the worker hands a message over. Posting never waits for the network.
pub trait Outbox {
    fn post(&mut self, url: &str, body: Value);
}

/// The live outbox: a bounded queue and one thread that sends from it. The thread starts with the first message.
#[derive(Default)]
pub struct Pinger {
    queue: Option<SyncSender<Job>>,
    finished: Option<Receiver<()>>,
}

impl Pinger {
    fn start(&mut self) -> SyncSender<Job> {
        let (queue, inbox) = mpsc::sync_channel::<Job>(QUEUE_SIZE);
        let (done, finished) = mpsc::channel();
        thread::spawn(move || {
            let mut courier = Courier::new(HttpSender::new(), SystemClock);
            for job in inbox {
                match courier.deliver(&job.url, &job.body) {
                    Delivery::Sent => log::info!("Discord: message sent"),
                    Delivery::Dropped(why) => log::warn!("Discord: message dropped ({})", redact(&why, &job.url)),
                }
            }
            let _ = done.send(());
        });
        self.finished = Some(finished);
        queue
    }
}

impl Outbox for Pinger {
    fn post(&mut self, url: &str, body: Value) {
        let queue = match self.queue.take() {
            Some(queue) => queue,
            None => self.start(),
        };
        match queue.try_send(Job { url: url.to_string(), body: body.to_string() }) {
            Ok(()) => self.queue = Some(queue),
            Err(TrySendError::Full(_)) => {
                log::warn!("Discord: too many messages are waiting, one was dropped");
                self.queue = Some(queue);
            }
            // The thread is gone. The next message starts a new one.
            Err(TrySendError::Disconnected(_)) => log::warn!("Discord: the sender stopped, one message was dropped"),
        }
    }
}

impl Drop for Pinger {
    /// Closes the queue and gives the thread a short time to send what is left.
    fn drop(&mut self) {
        self.queue = None;
        if let Some(finished) = self.finished.take() {
            let _ = finished.recv_timeout(CLOSE_WAIT);
        }
    }
}

#[cfg(any(test, feature = "dev-tools"))]
/// The outbox of a dry run: says what it would send and sends nothing.
pub struct DryOutbox;

#[cfg(any(test, feature = "dev-tools"))]
impl Outbox for DryOutbox {
    fn post(&mut self, _url: &str, body: Value) {
        let title = body["embeds"][0]["title"].as_str().unwrap_or_default();
        log::info!("dry run: would send the Discord message \"{title}\"");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakegame::PLAYER_NAME;
    use crate::world::Field;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    const URL: &str = "https://discord.com/api/webhooks/123456789012345678/AbC_dEf-123";
    const USER: &str = "123456789012345678";

    fn fish(name: &str, chance: &str, mutation: &str) -> FishInfo {
        FishInfo { name: Some(name.into()), weight: Some("2.5kg".into()), chance: Some(chance.into()), mutation: Some(mutation.into()) }
    }

    fn caught(fish: FishInfo) -> CatchRecord {
        CatchRecord {
            timestamp: "2026-12-17 10:00:00".into(),
            fish,
            duration: Duration::from_secs(8),
            success: true,
            config: "Dynamic".into(),
            rod: Some("Rod Of The Depths".into()),
            shake: None,
        }
    }

    fn all_on() -> Settings {
        Settings { ping_hunts: true, ping_events: true, ping_rare_catches: true, ping_session_summary: true, ..Settings::default() }
    }

    fn summary() -> Summary {
        Summary { runtime: Duration::from_secs(3_725), caught: 120, lost: 4, per_hour: Some(116.0), rarest: Some("Shiny Trout, 2.5kg (1/60,000)".into()) }
    }

    #[test]
    fn given_discord_webhook_addresses_when_checked_then_they_are_accepted() {
        for url in [
            URL,
            "https://discordapp.com/api/webhooks/1/token",
            "https://ptb.discord.com/api/webhooks/1/token",
            "https://canary.discord.com/api/webhooks/1/token",
            "https://canary.discordapp.com/api/webhooks/1/token",
            "https://discord.com/api/v10/webhooks/1/token",
            "https://discord.com/api/webhooks/1/token?thread_id=42",
        ] {
            assert!(is_webhook_url(url), "{url}");
        }
    }

    #[test]
    fn given_other_addresses_when_checked_then_they_are_refused() {
        for url in [
            "",
            "off",
            "http://discord.com/api/webhooks/1/token",
            "https://discord.com.evil.example/api/webhooks/1/token",
            "https://evil.example/discord.com/api/webhooks/1/token",
            "https://discord.com@evil.example/api/webhooks/1/token",
            "https://evil.discord.com/api/webhooks/1/token",
            "https://discord.com:8443/api/webhooks/1/token",
            "https://discord.com/api/webhooks/1",
            "https://discord.com/api/webhooks/1/",
            "https://discord.com/api/webhooks/abc/token",
            "https://discord.com/api/webhooks//token",
            "https://discord.com/api/webhooks/1/token/slack",
            "https://discord.com/api/webhooks/1/to ken",
            "https://discord.com/api/webhooks/1/token#x",
            "https://discord.com/api/webhooks/1/token?next=https://evil.example",
            "https://discord.com/channels/1/2",
            "https://DISCORD.com/api/webhooks/1/token",
            " https://discord.com/api/webhooks/1/token",
        ] {
            assert!(!is_webhook_url(url), "{url}");
        }
    }

    #[test]
    fn given_user_ids_when_checked_then_only_digits_of_an_id_length_pass() {
        assert!(is_user_id(USER));
        for text in ["", "1234", "12345678901234567a", "<@123456789012345678>", "123456789012345678901"] {
            assert!(!is_user_id(text), "{text}");
        }
    }

    #[test]
    fn given_an_error_text_with_the_webhook_in_it_when_redacted_then_neither_address_nor_token_is_left() {
        let text = format!("could not reach {URL}: token AbC_dEf-123 refused");
        let clean = redact(&text, URL);
        assert_eq!(clean, "could not reach [webhook]: token [webhook] refused");
        assert_eq!(redact("plain text", ""), "plain text");
    }

    #[test]
    fn given_percent_chances_when_read_then_they_become_one_in_n() {
        assert_eq!(odds("50%"), Some(2.0));
        assert_eq!(odds(" 0.5% "), Some(200.0));
        assert!((odds("0.77%").unwrap() - 129.87).abs() < 0.01);
        assert_eq!(odds("<0.01%").map(f64::round), Some(10_000.0));
    }

    #[test]
    fn given_one_in_n_chances_when_read_then_the_separators_are_dropped() {
        assert_eq!(odds("1/174,878"), Some(174_878.0));
        assert_eq!(odds("1/2,000"), Some(2_000.0));
        assert_eq!(odds("2/1000"), Some(500.0));
    }

    #[test]
    fn given_texts_that_are_no_chance_when_read_then_there_are_no_odds() {
        for text in ["", "?", "-", "0%", "-3%", "150%", "abc%", "1/0", "0/5", "1/x", "NaN%", "inf%"] {
            assert_eq!(odds(text), None, "{text}");
        }
    }

    #[test]
    fn given_the_default_threshold_when_a_plain_catch_is_judged_then_fifty_thousand_is_the_line() {
        let threshold = Settings::default().rare_chance;
        assert!(is_rare(&fish("Trout", "1/50,000", ""), threshold));
        assert!(is_rare(&fish("Trout", "1/174,878", ""), threshold));
        assert!(is_rare(&fish("Trout", "0.002%", ""), threshold), "0.002% is 1 in 50,000");
        assert!(!is_rare(&fish("Trout", "1/49,999", ""), threshold));
        assert!(!is_rare(&fish("Trout", "0.77%", ""), threshold));
    }

    #[test]
    fn given_a_mutation_when_a_catch_is_judged_then_ten_thousand_is_the_line() {
        let threshold = Settings::default().rare_chance;
        assert!(is_rare(&fish("Trout", "1/10,000", "Shiny"), threshold));
        assert!(is_rare(&fish("Trout", "0.01%", "Shiny Sparkling"), threshold));
        assert!(!is_rare(&fish("Trout", "1/9,999", "Shiny"), threshold));
        assert!(!is_rare(&fish("Trout", "1/10,000", ""), threshold), "no mutation, so the user's threshold counts");
        assert!(!is_rare(&fish("Trout", "1/10,000", "  "), threshold));
    }

    #[test]
    fn given_a_low_threshold_when_a_catch_is_judged_then_the_users_threshold_wins() {
        assert!(is_rare(&fish("Trout", "1%", ""), 100));
        assert!(!is_rare(&fish("Trout", "2%", ""), 100));
    }

    #[test]
    fn given_no_readable_chance_when_a_catch_is_judged_then_it_is_not_rare() {
        assert!(!is_rare(&FishInfo::default(), 2));
        assert!(!is_rare(&fish("Trout", "", "Shiny"), 2));
        assert!(!is_rare(&fish("Trout", "?", "Shiny"), 2));
    }

    #[test]
    fn given_a_rare_catch_when_the_message_is_built_then_it_names_the_fish_and_mentions() {
        let message = catch_message(&caught(fish("Big Trout", "1/60,000", "Shiny")), &all_on()).expect("a message");
        assert_eq!(message.title, "Rare catch: Big Trout");
        assert!(message.mention);
        let field = |name: &str| message.fields.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        assert_eq!(field("Chance"), Some("1/60,000"));
        assert_eq!(field("Weight"), Some("2.5kg"));
        assert_eq!(field("Mutation"), Some("Shiny"));
        assert_eq!(field("Rod"), Some("Rod Of The Depths"));
    }

    #[test]
    fn given_a_catch_that_is_common_lost_or_switched_off_when_judged_then_there_is_no_message() {
        assert_eq!(catch_message(&caught(fish("Trout", "12%", "")), &all_on()), None);
        let lost = CatchRecord { success: false, ..caught(fish("Trout", "1/60,000", "")) };
        assert_eq!(catch_message(&lost, &all_on()), None);
        let off = Settings { ping_rare_catches: false, ..all_on() };
        assert_eq!(catch_message(&caught(fish("Trout", "1/60,000", "")), &off), None);
    }

    #[test]
    fn given_world_events_when_messages_are_built_then_the_toggles_decide_and_only_hunt_starts_mention() {
        let started = WorldEvent::SpawnStarted { name: "Megalodon".into(), at_attach: false };
        let running = WorldEvent::SpawnStarted { name: "Whales".into(), at_attach: true };
        let ended = WorldEvent::SpawnEnded("Whales".into());
        let event = WorldEvent::Changed { field: Field::Event, from: NOTHING.into(), to: "Shiny Surge".into() };
        let over = WorldEvent::Changed { field: Field::Event, from: "Shiny Surge".into(), to: NOTHING.into() };
        let weather = WorldEvent::Changed { field: Field::Weather, from: "Rain".into(), to: "Clear".into() };
        let title = |event: &WorldEvent| world_message(event, &all_on()).map(|message| (message.title, message.mention));
        assert_eq!(title(&started), Some(("Hunt started: Megalodon".into(), true)));
        assert_eq!(title(&running), Some(("Hunt running: Whales".into(), true)));
        assert_eq!(title(&ended), Some(("Hunt ended: Whales".into(), false)));
        assert_eq!(title(&event), Some(("Server event: Shiny Surge".into(), false)));
        assert_eq!(title(&over), Some(("Server event ended: Shiny Surge".into(), false)));
        assert_eq!(title(&weather), None, "weather is logged, never pinged");

        let defaults = Settings::default();
        assert!(world_message(&started, &defaults).is_some(), "hunts are on by default");
        assert_eq!(world_message(&event, &defaults), None, "events are off by default");
        let no_hunts = Settings { ping_hunts: false, ..all_on() };
        assert_eq!(world_message(&started, &no_hunts), None);
        assert_eq!(world_message(&ended, &no_hunts), None);
    }

    #[test]
    fn given_a_stopped_macro_when_the_summary_is_built_then_it_has_the_five_figures() {
        let message = summary_message(&summary(), &all_on()).expect("a message");
        let expected = [("Runtime", "1:02:05"), ("Caught", "120"), ("Lost", "4"), ("Per hour", "116"), ("Rarest fish", "Shiny Trout, 2.5kg (1/60,000)")];
        let fields: Vec<(&str, &str)> = message.fields.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        assert_eq!(fields, expected);
        assert!(!message.mention);
        assert_eq!(summary_message(&summary(), &Settings::default()), None, "the summary is off by default");
        let empty = Summary { runtime: Duration::ZERO, caught: 0, lost: 0, per_hour: None, rarest: None };
        let message = summary_message(&empty, &all_on()).expect("a message");
        assert_eq!(message.fields[3].1, "-");
        assert_eq!(message.fields[4].1, "-");
    }

    #[test]
    fn given_a_fish_when_labelled_then_unread_parts_are_left_out() {
        assert_eq!(fish_label(&fish("Trout", "1/60,000", "Shiny")), "Shiny Trout, 2.5kg (1/60,000)");
        assert_eq!(fish_label(&FishInfo { name: Some("Trout".into()), ..FishInfo::default() }), "Trout");
        assert_eq!(fish_label(&FishInfo::default()), "Unknown fish");
    }

    /// Every message the app can build, from inputs like the real ones.
    fn every_message() -> Vec<Message> {
        let settings = all_on();
        let events = [
            WorldEvent::SpawnStarted { name: "Megalodon".into(), at_attach: false },
            WorldEvent::SpawnStarted { name: "Whales".into(), at_attach: true },
            WorldEvent::SpawnEnded("Whales".into()),
            WorldEvent::Changed { field: Field::Event, from: NOTHING.into(), to: "Shiny Surge".into() },
            WorldEvent::Changed { field: Field::AdminEvent, from: NOTHING.into(), to: "Double XP".into() },
        ];
        let mut messages: Vec<Message> = events.iter().filter_map(|event| world_message(event, &settings)).collect();
        messages.extend(catch_message(&caught(fish("Big Trout", "1/60,000", "Shiny")), &settings));
        messages.extend(summary_message(&summary(), &settings));
        messages.push(test_message());
        messages
    }

    #[test]
    fn given_every_kind_of_message_when_built_then_none_holds_the_player_name_or_a_region() {
        let messages = every_message();
        assert_eq!(messages.len(), 8);
        for message in messages {
            let text = payload(&message, USER).to_string().to_lowercase();
            assert!(!text.contains(&PLAYER_NAME.to_lowercase()), "{text}");
            assert!(!text.contains("region"), "{text}");
        }
    }

    #[test]
    fn given_a_game_value_that_holds_the_player_name_when_the_message_is_scrubbed_then_the_name_is_gone() {
        let zone = format!("{PLAYER_NAME}'s Hunt");
        let event = WorldEvent::SpawnStarted { name: zone, at_attach: false };
        let mut message = world_message(&event, &all_on()).expect("a message");
        message.description = format!("seen by {}", PLAYER_NAME.to_uppercase());
        message.fields.push((PLAYER_NAME.to_string(), format!("rod of {}", PLAYER_NAME.to_lowercase())));
        let clean = message.without(&[PLAYER_NAME.to_string()]);
        assert_eq!(clean.title, "Hunt started: [player]'s Hunt");
        let text = payload(&clean, USER).to_string().to_lowercase();
        assert!(!text.contains(&PLAYER_NAME.to_lowercase()), "{text}");
        assert!(clean.mention);
    }

    #[test]
    fn given_names_too_short_to_be_a_player_when_scrubbing_then_the_message_is_left_alone() {
        let message = test_message();
        assert_eq!(message.clone().without(&["".into(), "e".into(), "<n".into()]), message);
    }

    #[test]
    fn given_a_message_with_a_mention_when_the_payload_is_built_then_only_that_user_can_be_mentioned() {
        let message = Message { title: "Hunt started: @everyone".into(), description: "d".into(), fields: vec![("Chance".into(), "".into())], mention: true };
        let body = payload(&message, USER);
        assert_eq!(body["content"], format!("<@{USER}>"));
        assert_eq!(body["allowed_mentions"], json!({ "parse": [], "users": [USER] }));
        assert_eq!(body["embeds"][0]["title"], "Hunt started: @everyone");
        assert_eq!(body["embeds"][0]["fields"][0], json!({ "name": "Chance", "value": "-", "inline": true }));
        assert_eq!(body["username"], "Lurebound");
    }

    #[test]
    fn given_no_user_id_or_no_mention_when_the_payload_is_built_then_nobody_is_mentioned() {
        let mention = test_message();
        let quiet = Message { mention: false, ..test_message() };
        for body in [payload(&mention, ""), payload(&mention, "not-an-id"), payload(&quiet, USER)] {
            assert!(body.get("content").is_none());
            assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
        }
    }

    #[test]
    fn given_a_very_long_text_when_the_payload_is_built_then_it_is_cut_to_discords_limits() {
        let long = "x".repeat(5_000);
        let message = Message { title: long.clone(), description: long.clone(), fields: vec![(long.clone(), long)], mention: false };
        let body = payload(&message, "");
        let length = |value: &Value| value.as_str().map_or(0, |text| text.chars().count());
        assert_eq!(length(&body["embeds"][0]["title"]), TITLE_MAX);
        assert_eq!(length(&body["embeds"][0]["description"]), DESCRIPTION_MAX);
        assert_eq!(length(&body["embeds"][0]["fields"][0]["name"]), TITLE_MAX);
        assert_eq!(length(&body["embeds"][0]["fields"][0]["value"]), FIELD_MAX);
    }

    #[test]
    fn given_a_429_when_the_wait_is_read_then_the_body_wins_over_the_header_and_it_is_capped() {
        assert_eq!(retry_after(Some("7"), r#"{"message":"You are being rate limited.","retry_after":1.5,"global":false}"#), Duration::from_millis(1_500));
        assert_eq!(retry_after(Some("7"), "not json"), Duration::from_secs(7));
        assert_eq!(retry_after(None, ""), DEFAULT_RETRY_AFTER);
        assert_eq!(retry_after(Some("soon"), "{}"), DEFAULT_RETRY_AFTER);
        assert_eq!(retry_after(None, r#"{"retry_after":-4}"#), DEFAULT_RETRY_AFTER);
        assert_eq!(retry_after(None, r#"{"retry_after":86400}"#), MAX_RETRY_AFTER);
        assert_eq!(retry_after(None, r#"{"retry_after":1e30}"#), MAX_RETRY_AFTER);
    }

    /// A clock that only moves when something sleeps on it.
    #[derive(Clone)]
    struct FakeClock {
        now: Rc<Cell<Instant>>,
        slept: Rc<RefCell<Vec<Duration>>>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self { now: Rc::new(Cell::new(Instant::now())), slept: Rc::default() }
        }

        fn advance(&self, time: Duration) {
            self.now.set(self.now.get() + time);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.now.get()
        }

        fn sleep(&mut self, time: Duration) {
            self.slept.borrow_mut().push(time);
            self.advance(time);
        }
    }

    /// Answers each request with the next scripted reply and notes when it was asked.
    struct FakeSender {
        replies: VecDeque<Reply>,
        clock: FakeClock,
        asked_at: Rc<RefCell<Vec<Instant>>>,
        bodies: Rc<RefCell<Vec<String>>>,
    }

    impl Sender for FakeSender {
        fn send(&mut self, url: &str, body: &str) -> Reply {
            assert_eq!(url, URL);
            self.asked_at.borrow_mut().push(self.clock.now());
            self.bodies.borrow_mut().push(body.to_string());
            self.replies.pop_front().unwrap_or(Reply::Sent)
        }
    }

    struct Rig {
        courier: Courier<FakeSender, FakeClock>,
        clock: FakeClock,
        asked_at: Rc<RefCell<Vec<Instant>>>,
        bodies: Rc<RefCell<Vec<String>>>,
        start: Instant,
    }

    impl Rig {
        fn new(replies: &[Reply]) -> Self {
            let clock = FakeClock::new();
            let (asked_at, bodies) = (Rc::default(), Rc::default());
            let sender = FakeSender { replies: replies.iter().cloned().collect(), clock: clock.clone(), asked_at: Rc::clone(&asked_at), bodies: Rc::clone(&bodies) };
            let start = clock.now();
            Self { courier: Courier::new(sender, clock.clone()), clock, asked_at, bodies, start }
        }

        /// When each request was made, in seconds since the start.
        fn request_times(&self) -> Vec<f64> {
            self.asked_at.borrow().iter().map(|at| at.saturating_duration_since(self.start).as_secs_f64()).collect()
        }
    }

    #[test]
    fn given_three_messages_at_once_when_delivered_then_the_requests_are_two_seconds_apart() {
        let mut rig = Rig::new(&[]);
        for body in ["one", "two", "three"] {
            assert_eq!(rig.courier.deliver(URL, body), Delivery::Sent);
        }
        assert_eq!(rig.request_times(), vec![0.0, 2.0, 4.0]);
        assert_eq!(*rig.bodies.borrow(), vec!["one", "two", "three"]);
    }

    #[test]
    fn given_a_quiet_spell_when_the_next_message_comes_then_it_is_sent_at_once() {
        let mut rig = Rig::new(&[]);
        rig.courier.deliver(URL, "one");
        rig.clock.advance(Duration::from_secs(30));
        rig.courier.deliver(URL, "two");
        assert_eq!(rig.request_times(), vec![0.0, 30.0]);
        assert!(rig.clock.slept.borrow().is_empty());
    }

    #[test]
    fn given_a_message_sent_half_a_second_ago_when_the_next_comes_then_only_the_rest_of_the_gap_is_waited() {
        let mut rig = Rig::new(&[]);
        rig.courier.deliver(URL, "one");
        rig.clock.advance(Duration::from_millis(500));
        rig.courier.deliver(URL, "two");
        assert_eq!(*rig.clock.slept.borrow(), vec![Duration::from_millis(1_500)]);
        assert_eq!(rig.request_times(), vec![0.0, 2.0]);
    }

    #[test]
    fn given_a_429_when_delivering_then_the_asked_wait_is_kept_before_the_same_message_is_sent_again() {
        let mut rig = Rig::new(&[Reply::RateLimited(Duration::from_secs(7)), Reply::Sent]);
        assert_eq!(rig.courier.deliver(URL, "one"), Delivery::Sent);
        assert_eq!(rig.request_times(), vec![0.0, 7.0]);
        assert_eq!(*rig.bodies.borrow(), vec!["one", "one"]);
    }

    #[test]
    fn given_a_429_with_a_short_wait_when_delivering_then_the_two_second_gap_still_holds() {
        let mut rig = Rig::new(&[Reply::RateLimited(Duration::from_millis(300)), Reply::Sent]);
        assert_eq!(rig.courier.deliver(URL, "one"), Delivery::Sent);
        assert_eq!(rig.request_times(), vec![0.0, 2.0]);
    }

    #[test]
    fn given_a_429_asking_for_hours_when_delivering_then_the_wait_is_capped() {
        let mut rig = Rig::new(&[Reply::RateLimited(Duration::from_secs(86_400)), Reply::Sent]);
        assert_eq!(rig.courier.deliver(URL, "one"), Delivery::Sent);
        assert_eq!(rig.request_times(), vec![0.0, MAX_RETRY_AFTER.as_secs_f64()]);
    }

    #[test]
    fn given_three_failures_when_delivering_then_the_message_is_dropped_and_the_next_one_is_still_sent() {
        let failed = || Reply::Failed("no network".into());
        let mut rig = Rig::new(&[failed(), failed(), failed(), Reply::Sent]);
        assert_eq!(rig.courier.deliver(URL, "one"), Delivery::Dropped("no network, after 3 tries".into()));
        assert_eq!(rig.request_times(), vec![0.0, 2.0, 4.0]);
        assert_eq!(rig.courier.deliver(URL, "two"), Delivery::Sent);
        assert_eq!(rig.request_times(), vec![0.0, 2.0, 4.0, 6.0]);
        assert_eq!(rig.bodies.borrow().last().map(String::as_str), Some("two"));
    }

    #[test]
    fn given_two_failures_then_success_when_delivering_then_the_message_is_sent() {
        let mut rig = Rig::new(&[Reply::Failed("timeout".into()), Reply::RateLimited(Duration::from_secs(1)), Reply::Sent]);
        assert_eq!(rig.courier.deliver(URL, "one"), Delivery::Sent);
        assert_eq!(rig.asked_at.borrow().len(), 3);
    }

    #[test]
    fn given_endless_429s_when_delivering_then_the_message_is_dropped_after_three_tries() {
        let limited = || Reply::RateLimited(Duration::from_secs(3));
        let mut rig = Rig::new(&[limited(), limited(), limited(), limited()]);
        assert_eq!(rig.courier.deliver(URL, "one"), Delivery::Dropped("rate limited, after 3 tries".into()));
        assert_eq!(rig.request_times(), vec![0.0, 3.0, 6.0]);
    }

    #[test]
    fn given_a_refused_webhook_when_delivering_then_it_is_dropped_without_asking_again() {
        let mut rig = Rig::new(&[Reply::Refused("HTTP 404".into()), Reply::Sent]);
        assert_eq!(rig.courier.deliver(URL, "one"), Delivery::Dropped("HTTP 404".into()));
        assert_eq!(rig.asked_at.borrow().len(), 1);
    }

    #[test]
    fn given_a_dry_outbox_when_a_message_is_posted_then_nothing_is_sent_and_nothing_panics() {
        DryOutbox.post(URL, payload(&test_message(), USER));
    }
}

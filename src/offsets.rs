// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use std::{fs, io};

use serde_json::{Map, Value, json};

pub type Offsets = HashMap<String, usize>;

/// The only keys the program looks up. docs/OFFSET_SOURCES.md says what each source calls them.
const KEYS: [&str; 31] = [
    "FakeDataModelPointer",
    "FakeDataModelToDataModel",
    "VisualEnginePointer",
    "VisualEngineToDataModel1",
    "VisualEngineToDataModel2",
    "ViewportDimensions",
    "ViewMatrix",
    "PlaceId",
    "GameId",
    "LocalPlayer",
    "Name",
    "NameContainer",
    "ClassDescriptor",
    "ClassDescriptorToClassName",
    "Children",
    "Parent",
    "StringLength",
    "Value",
    "Text",
    "Image",
    "TextColor3",
    "Visible",
    "Position",
    "Size",
    "ScreenGuiEnabled",
    "AbsolutePosition",
    "AbsoluteSize",
    "PartPrimitive",
    "PrimitivePosition",
    // Optional, read only to tell how the Nuke minigame ended: not every source lists them.
    "SoundIsPlaying",
    "TextTransparency",
];
const REQUIRED_KEY: &str = "FakeDataModelPointer";
/// Where the length sits in a 64-bit MSVC `std::string`, for sources that do not say.
const DEFAULT_STRING_LENGTH: usize = 16;

/// Long enough for a slow connection, short enough that the attach loop is not stuck behind a dead host.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const USER_AGENT: &str = "fisch-macro";
const NO_SOURCE: &str = "no offsets source is enabled";

const VAULT_BASE: &str = "https://brn3d.github.io/0x67";
/// The 0x67 folder used, and the name it gives its per-build file. Only "theo" publishes every key
/// the in-game GUI check needs; the other dumpers on the site leave some out (see docs/OFFSET_SOURCES.md).
const VAULT_FOLDERS: [(&str, &str); 1] = [("theo", "Offsets.json")];
const IMTHEO_BASE: &str = "https://offsets.imtheo.lol";
/// The OpenMacro offsets API and its mirror.
const OPENMACRO_BASES: [&str; 2] = ["https://openmacro.net/api/v2/offsets", "https://swift-proxy.openmacro.workers.dev/api/v2/offsets"];
/// Roblox's own answer for the public Windows build. Launchers such as Bloxstrap can put a player on another
/// channel, whose build no offsets site lists; that build is often the same code, so the public build's
/// offsets are tried and the in-game check decides whether they fit.
const PUBLIC_BUILD_URL: &str = "https://clientsettingscdn.roblox.com/v2/client-version/WindowsPlayer";
/// What the worker asks for when the Roblox folder has no build name: only the public build's offsets.
pub const UNKNOWN_BUILD: &str = "unknown build";
/// How long Roblox's answer for the public build is reused before it is asked again.
const PUBLIC_BUILD_FOR: Duration = Duration::from_secs(300);
/// The public build last read from Roblox, and when.
static PUBLIC_BUILD: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// Names in a flat per-build file (the `0x108` folder of the 0x67 site): their name, our key.
const FLAT_NAMES: [(&str, &str); 24] = [
    ("FakeDataModelPointer", "FakeDataModelPointer"),
    ("FakeDataModelToDataModel", "FakeDataModelToDataModel"),
    ("VisualEnginePointer", "VisualEnginePointer"),
    ("VisualEngineToDataModel1", "VisualEngineToDataModel1"),
    ("VisualEngineToDataModel2", "VisualEngineToDataModel2"),
    ("Dimensions", "ViewportDimensions"),
    ("viewmatrix", "ViewMatrix"),
    ("PlaceId", "PlaceId"),
    ("GameId", "GameId"),
    ("LocalPlayer", "LocalPlayer"),
    ("Name", "Name"),
    ("ClassDescriptor", "ClassDescriptor"),
    ("ClassDescriptorToClassName", "ClassDescriptorToClassName"),
    ("Children", "Children"),
    ("Parent", "Parent"),
    ("StringLength", "StringLength"),
    ("Value", "Value"),
    ("TextLabelText", "Text"),
    ("FrameVisible", "Visible"),
    ("FramePositionX", "Position"),
    ("FrameSizeX", "Size"),
    ("ScreenGuiEnabled", "ScreenGuiEnabled"),
    ("Primitive", "PartPrimitive"),
    ("Position", "PrimitivePosition"),
];

/// Names in a file grouped by class (the `theo` and `jonah` folders, offsets.imtheo.lol, the OpenMacro API):
/// their section, their field, our key. When two rows give the same key, the first one present wins.
const SECTION_NAMES: [(&str, &str, &str); 34] = [
    ("FakeDataModel", "Pointer", "FakeDataModelPointer"),
    ("FakeDataModel", "RealDataModel", "FakeDataModelToDataModel"),
    ("VisualEngine", "Pointer", "VisualEnginePointer"),
    ("VisualEngine", "FakeDataModel", "VisualEngineToDataModel1"),
    ("VisualEngine", "Dimensions", "ViewportDimensions"),
    ("VisualEngine", "ViewMatrix", "ViewMatrix"),
    ("DataModel", "PlaceId", "PlaceId"),
    ("DataModel", "GameId", "GameId"),
    ("Player", "LocalPlayer", "LocalPlayer"),
    ("Players", "LocalPlayer", "LocalPlayer"),
    ("Instance", "Name", "Name"),
    ("Instance", "ClassDescriptor", "ClassDescriptor"),
    ("Instance", "ClassName", "ClassDescriptorToClassName"),
    ("Instance", "ChildrenStart", "Children"),
    ("Instance", "Parent", "Parent"),
    ("Misc", "StringLength", "StringLength"),
    ("Misc", "Value", "Value"),
    ("Value", "Value", "Value"),
    ("GuiObject", "Text", "Text"),
    ("TextLabel", "Text", "Text"),
    ("GuiObject", "Image", "Image"),
    ("GuiObject", "TextColor3", "TextColor3"),
    ("TextLabel", "TextColor3", "TextColor3"),
    ("GuiObject", "Visible", "Visible"),
    ("GuiObject", "Position", "Position"),
    ("GuiObject", "Size", "Size"),
    ("GuiObject", "ScreenGui_Enabled", "ScreenGuiEnabled"),
    ("GuiBase2D", "AbsolutePosition", "AbsolutePosition"),
    ("GuiBase2D", "AbsoluteSize", "AbsoluteSize"),
    ("BasePart", "Primitive", "PartPrimitive"),
    ("Primitive", "Position", "PrimitivePosition"),
    ("Sound", "IsPlaying", "SoundIsPlaying"),
    ("TextLabel", "TextTransparency", "TextTransparency"),
    ("GuiObject", "TextTransparency", "TextTransparency"),
];

#[derive(Debug)]
pub enum Fetch {
    Downloaded(Value),
    NotPublished,
    Unreachable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Api,
    Saved,
    Bundled,
    /// Another build's layout with the moving addresses found in the running game.
    Found,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Origin::Api => "downloaded",
            Origin::Saved => "saved copy",
            Origin::Bundled => "bundled copy",
            Origin::Found => "found by Lurebound",
        }
    }
}

#[derive(Debug)]
pub enum Choice {
    Use { offsets: Offsets, feed: Value, origin: Origin },
    WaitingForBuild,
    Offline(String),
}

pub struct Sources {
    pub fetched: Fetch,
    pub saved: Option<Value>,
    pub bundled: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OffsetsStatus {
    Unknown,
    Fetching { build: String },
    Ok { build: String, origin: Origin },
    WaitingForBuild { build: String },
    Offline { build: String },
    Checking { build: String },
    DontFit { build: String },
}

#[derive(Debug, Clone, Default)]
pub struct SourceOptions {
    pub custom_url: String,
    pub openmacro: bool,
    pub rejected: Vec<String>,
}

/// A public place that publishes offsets, in the order they are asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Custom,
    Vault,
    Imtheo,
    OpenMacro,
}

impl Source {
    const ALL: [Source; 4] = [Source::Custom, Source::Vault, Source::Imtheo, Source::OpenMacro];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Source::Custom => "custom",
            Source::Vault => "0x67",
            Source::Imtheo => "imtheo",
            Source::OpenMacro => "openmacro",
        }
    }

    fn is_on(self, options: &SourceOptions) -> bool {
        match self {
            Source::Custom => !options.custom_url.trim().is_empty(),
            Source::Vault | Source::Imtheo => true,
            Source::OpenMacro => options.openmacro,
        }
    }
}

/// What one source answered for one build.
#[derive(Debug)]
pub(crate) enum Outcome {
    Feed(Value),
    NotPublished,
    Failed(String),
}

/// What one request brought back.
enum Reply {
    Json(Value),
    Missing,
    Failed(String),
}

/// A positive offset from a JSON number, or from a string in decimal or `0x` hex.
fn as_offset(value: &Value) -> Option<usize> {
    let number = match value {
        Value::Number(number) => number.as_u64()?,
        Value::String(text) => parse_integer(text.trim())?,
        _ => return None,
    };
    usize::try_from(number).ok().filter(|&offset| offset > 0)
}

fn parse_integer(text: &str) -> Option<u64> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// The lookup table of a normalised feed.
pub fn flatten(feed: &Value) -> Result<Offsets, String> {
    let listed = feed.get("offsets").and_then(Value::as_object).ok_or("no 'offsets' section")?;
    let mut offsets: Offsets = KEYS.iter().filter_map(|&key| Some((key.to_string(), as_offset(listed.get(key)?)?))).collect();
    offsets.entry("StringLength".into()).or_insert(DEFAULT_STRING_LENGTH);
    if let Some(&to_data_model) = offsets.get("FakeDataModelToDataModel") {
        offsets.entry("VisualEngineToDataModel2".into()).or_insert(to_data_model);
    }
    if !offsets.contains_key(REQUIRED_KEY) {
        return Err(format!("{REQUIRED_KEY} missing from offsets"));
    }
    Ok(offsets)
}

pub fn feed_version(feed: &Value) -> Option<&str> {
    feed.get("version")?.as_str()
}

pub fn feed_source(feed: &Value) -> Option<&str> {
    feed.get("source")?.as_str()
}

/// A source's build name and its offsets under our key names.
type Named = (String, Map<String, Value>);

/// Reads a body that is already in the normalised shape.
fn named_from_normalised(body: &Value) -> Option<Named> {
    let listed = body.get("offsets")?.as_object()?;
    let offsets = KEYS.iter().filter_map(|&key| Some((key.to_string(), json!(as_offset(listed.get(key)?)?)))).collect();
    Some((feed_version(body)?.to_string(), offsets))
}

/// Reads a flat object of names, with the build under `RobloxVersion`.
fn named_from_flat(body: &Value) -> Option<Named> {
    let version = body.get("RobloxVersion")?.as_str()?.to_string();
    let offsets = FLAT_NAMES.iter().filter_map(|&(theirs, ours)| Some((ours.to_string(), json!(as_offset(body.get(theirs)?)?)))).collect();
    Some((version, offsets))
}

/// Reads offsets grouped by class: section, then field.
fn named_from_sections(body: &Value) -> Option<Named> {
    let sections = body.get("Offsets").or_else(|| body.get("offsets"))?.as_object()?;
    let mut offsets = Map::new();
    for (section, field, ours) in SECTION_NAMES {
        let found = sections.get(section).and_then(|fields| fields.get(field)).and_then(as_offset);
        if let Some(offset) = found.filter(|_| !offsets.contains_key(ours)) {
            offsets.insert(ours.to_string(), json!(offset));
        }
    }
    Some((sections_version(body)?.to_string(), offsets))
}

fn sections_version(body: &Value) -> Option<&str> {
    let named = body.get("Roblox Version").or_else(|| body.get("version"));
    named.or_else(|| body.get("metadata")?.get("roblox_version"))?.as_str()
}

/// Turns a source's answer into a normalised feed. None when no known shape yields the required key.
pub(crate) fn normalise(body: &Value, source_id: &str) -> Option<Value> {
    let readers = [named_from_normalised, named_from_flat, named_from_sections];
    let (version, offsets) = readers.iter().filter_map(|read| read(body)).find(|(_, offsets)| offsets.contains_key(REQUIRED_KEY))?;
    Some(json!({ "version": version, "source": source_id, "offsets": offsets }))
}

/// Judges one source's answer for the build that was asked for.
pub(crate) fn judge(body: &Value, source_id: &str, build: &str) -> Outcome {
    let Some(feed) = normalise(body, source_id) else {
        return Outcome::Failed(format!("the answer has no {REQUIRED_KEY}"));
    };
    match feed_version(&feed) {
        Some(version) if version == build => Outcome::Feed(feed),
        other => Outcome::Failed(format!("the answer is for build {}", other.unwrap_or("unknown"))),
    }
}

/// True when a 0x67 `index.json` lists the build.
pub(crate) fn index_lists(index: &Value, build: &str) -> bool {
    index.get("versions").and_then(Value::as_array).is_some_and(|versions| versions.iter().any(|version| version.as_str() == Some(build)))
}

/// The sources to ask, in order: switched on and not rejected.
pub(crate) fn enabled(options: &SourceOptions) -> Vec<Source> {
    let rejected = |source: Source| options.rejected.iter().any(|id| id == source.id());
    Source::ALL.into_iter().filter(|&source| source.is_on(options) && !rejected(source)).collect()
}

/// The first feed wins. Without one, any "not published" answer beats a failure.
pub(crate) fn combine(outcomes: impl IntoIterator<Item = Outcome>) -> Fetch {
    let mut not_published = false;
    let mut reason = NO_SOURCE.to_string();
    for outcome in outcomes {
        match outcome {
            Outcome::Feed(feed) => return Fetch::Downloaded(feed),
            Outcome::NotPublished => not_published = true,
            Outcome::Failed(why) => reason = why,
        }
    }
    if not_published { Fetch::NotPublished } else { Fetch::Unreachable(reason) }
}

/// One round of questions about one build. Only the build name is ever sent.
struct Ask<'a> {
    agent: ureq::Agent,
    build: &'a str,
    options: &'a SourceOptions,
}

impl Ask<'_> {
    fn source(&self, source: Source) -> Outcome {
        let outcome = match source {
            Source::Custom => self.custom(),
            Source::Vault => self.vault(),
            Source::Imtheo => self.judged(self.get(&format!("{IMTHEO_BASE}/{}/offsets.json", self.build)), Source::Imtheo),
            Source::OpenMacro => self.openmacro(),
        };
        match outcome {
            Outcome::Failed(why) => Outcome::Failed(format!("{}: {why}", source.id())),
            other => other,
        }
    }

    fn custom(&self) -> Outcome {
        let url = self.options.custom_url.trim().replace("{version}", self.build);
        self.judged(self.get(&url), Source::Custom)
    }

    /// Asks each folder's index first, so a build that is not listed costs no second request.
    fn vault(&self) -> Outcome {
        for (folder, file) in VAULT_FOLDERS {
            match self.get(&format!("{VAULT_BASE}/{folder}/index.json")) {
                Reply::Json(index) if index_lists(&index, self.build) => {
                    return self.judged(self.get(&format!("{VAULT_BASE}/{folder}/{}/{file}", self.build)), Source::Vault);
                }
                Reply::Json(_) | Reply::Missing => {}
                Reply::Failed(why) => return Outcome::Failed(why),
            }
        }
        Outcome::NotPublished
    }

    /// The mirror is asked only when the first host gave no usable answer.
    fn openmacro(&self) -> Outcome {
        let mut last = Outcome::NotPublished;
        for base in OPENMACRO_BASES {
            last = self.judged(self.get(&format!("{base}/{}", self.build)), Source::OpenMacro);
            if !matches!(last, Outcome::Failed(_)) {
                break;
            }
        }
        last
    }

    fn judged(&self, reply: Reply, source: Source) -> Outcome {
        match reply {
            Reply::Json(body) => judge(&body, source.id(), self.build),
            Reply::Missing => Outcome::NotPublished,
            Reply::Failed(why) => Outcome::Failed(why),
        }
    }

    fn get(&self, url: &str) -> Reply {
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return Reply::Failed("only http and https addresses are asked".into());
        }
        match self.agent.get(url).call() {
            Ok(mut response) => match response.body_mut().read_to_string() {
                Ok(text) => serde_json::from_str(&text).map_or_else(|e| Reply::Failed(format!("bad JSON ({e})")), Reply::Json),
                Err(e) => Reply::Failed(e.to_string()),
            },
            Err(ureq::Error::StatusCode(404)) => Reply::Missing,
            Err(e) => Reply::Failed(e.to_string()),
        }
    }
}

/// Asks the enabled sources in order for the offsets of one build and stops at the first feed.
/// When none has that build, the public build's offsets are fetched and labelled for it.
pub fn fetch_with(version_hash: &str, options: &SourceOptions) -> Fetch {
    let config = ureq::Agent::config_builder().timeout_global(Some(REQUEST_TIMEOUT)).user_agent(USER_AGENT).build();
    let agent = ureq::Agent::new_with_config(config);
    let own = if crate::process::is_build_name(version_hash) {
        let ask = Ask { agent: agent.clone(), build: version_hash, options };
        combine(enabled(options).into_iter().map(|source| ask.source(source)))
    } else {
        Fetch::NotPublished
    };
    // Only a build no site has is borrowed for: a site that failed may have it on the next try.
    if !matches!(own, Fetch::NotPublished) {
        return own;
    }
    let asker = Ask { agent: agent.clone(), build: version_hash, options };
    let public = cached_public_build().or_else(|| {
        let Reply::Json(body) = asker.get(PUBLIC_BUILD_URL) else { return None };
        let name = public_build(&body)?.to_string();
        if let Ok(mut cache) = PUBLIC_BUILD.lock() {
            *cache = Some((Instant::now(), name.clone()));
        }
        Some(name)
    });
    let Some(public) = public.filter(|public| public != version_hash) else { return own };
    let ask = Ask { agent, build: &public, options };
    match combine(enabled(options).into_iter().map(|source| ask.source(source))) {
        Fetch::Downloaded(feed) => Fetch::Downloaded(borrowed(feed, version_hash, &public)),
        _ => own,
    }
}

/// The public build read in the last few minutes, if any.
fn cached_public_build() -> Option<String> {
    let cache = PUBLIC_BUILD.lock().ok()?;
    cache.as_ref().filter(|(at, _)| at.elapsed() < PUBLIC_BUILD_FOR).map(|(_, name)| name.clone())
}

/// The public build's name in Roblox's client-version answer.
pub(crate) fn public_build(body: &Value) -> Option<&str> {
    body.get("clientVersionUpload")?.as_str().filter(|name| crate::process::is_build_name(name))
}

/// A feed for `public` relabelled for `build`, keeping where it came from.
pub(crate) fn borrowed(mut feed: Value, build: &str, public: &str) -> Value {
    if let Some(fields) = feed.as_object_mut() {
        fields.insert("version".into(), json!(build));
        fields.insert("borrowed_from".into(), json!(public));
    }
    feed
}

/// The public build whose offsets a feed was borrowed from, if it was.
pub fn feed_borrowed_from(feed: &Value) -> Option<&str> {
    feed.get("borrowed_from")?.as_str()
}

/// The table for `version_hash`, or why the feed cannot give one.
fn fit(version_hash: &str, feed: &Value) -> Result<Offsets, String> {
    match feed_version(feed) {
        Some(version) if version == version_hash => flatten(feed),
        other => Err(format!("the API answered for build {}", other.unwrap_or("unknown"))),
    }
}

/// Picks the offsets to use: the downloaded feed, else the saved copy, else the bundled one.
pub fn choose(version_hash: &str, sources: Sources) -> Choice {
    let Sources { fetched, saved, bundled } = sources;
    let without_fallback = match fetched {
        Fetch::Downloaded(feed) => match fit(version_hash, &feed) {
            Ok(offsets) => return Choice::Use { offsets, feed, origin: Origin::Api },
            Err(reason) => Choice::Offline(reason),
        },
        Fetch::NotPublished => Choice::WaitingForBuild,
        Fetch::Unreachable(reason) => Choice::Offline(reason),
    };
    let copies = [(saved, Origin::Saved), (Some(bundled), Origin::Bundled)];
    let fallback = copies.into_iter().find_map(|(copy, origin)| {
        let feed = copy?;
        let offsets = fit(version_hash, &feed).ok()?;
        Some(Choice::Use { offsets, feed, origin })
    });
    fallback.unwrap_or(without_fallback)
}

fn saved_path() -> PathBuf {
    let folder = std::env::var_os("APPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
    folder.join("fisch-macro").join("offsets.json")
}

pub fn read_saved() -> Option<Value> {
    read_at(&saved_path())
}

pub fn save(feed: &Value) -> io::Result<()> {
    save_at(&saved_path(), feed)
}

pub(crate) fn read_at(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Writes beside the file first and renames over it, so a crash never leaves half a file.
pub(crate) fn save_at(path: &Path, feed: &Value) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".tmp");
    fs::write(&partial, feed.to_string())?;
    fs::rename(&partial, path)
}

/// Release builds carry no third-party offsets.
#[cfg(not(test))]
pub fn bundled() -> Value {
    Value::Null
}

/// The synthetic fixture: invented values, not taken from any real feed.
#[cfg(test)]
pub fn bundled() -> Value {
    serde_json::from_str(include_str!("testdata/offsets_fixture.json")).expect("the fixture is JSON")
}

pub fn offsets_line(status: &OffsetsStatus) -> String {
    let named = |build: &String| if build == UNKNOWN_BUILD { "this Roblox".to_string() } else { format!("build {build}") };
    match status {
        OffsetsStatus::Unknown => "Offsets not checked yet".into(),
        OffsetsStatus::Fetching { build } => format!("Fetching offsets for {}", named(build)),
        OffsetsStatus::Ok { build, origin } => format!("Offsets ok for {} ({})", named(build), origin.label()),
        OffsetsStatus::WaitingForBuild { build } => format!("Waiting for offsets for new Roblox {}", named(build)),
        OffsetsStatus::Offline { build } => format!("Offline: could not get offsets for {}", named(build)),
        OffsetsStatus::Checking { build } => format!("Checking offsets for {} against Roblox", named(build)),
        OffsetsStatus::DontFit { build } => format!("Offsets for {} do not work in this Roblox", named(build)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILD: &str = "version-1111aaaa2222bbbb";
    const OTHER_BUILD: &str = "version-3333cccc4444dddd";
    const FIXTURE_BUILD: &str = "version-0f1e2d3c4b5a6978";

    fn feed_for(build: &str) -> Value {
        json!({ "version": build, "source": "test", "offsets": { "FakeDataModelPointer": 4096, "FakeDataModelToDataModel": 448, "Name": 176 } })
    }

    fn sources(fetched: Fetch, saved: Option<Value>, bundled: Value) -> Sources {
        Sources { fetched, saved, bundled }
    }

    fn origin_of(choice: &Choice) -> Option<Origin> {
        match choice {
            Choice::Use { origin, .. } => Some(*origin),
            _ => None,
        }
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fisch-macro-offsets-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("offsets.json")
    }

    #[test]
    fn flatten_skips_zero_and_fills_the_defaults() {
        let mut feed = feed_for(BUILD);
        feed["offsets"]["Parent"] = json!(0);
        let offsets = flatten(&feed).unwrap();
        assert!(!offsets.contains_key("Parent"));
        assert_eq!(offsets["FakeDataModelPointer"], 4096);
        assert_eq!(offsets["Name"], 176);
        assert_eq!(offsets["StringLength"], 16);
        assert_eq!(offsets["VisualEngineToDataModel2"], offsets["FakeDataModelToDataModel"]);
        assert_eq!(feed_version(&feed), Some(BUILD));
        assert_eq!(feed_source(&feed), Some("test"));
    }

    #[test]
    fn flatten_keeps_values_the_feed_gives_for_the_defaulted_keys() {
        let mut feed = feed_for(BUILD);
        feed["offsets"]["StringLength"] = json!(24);
        feed["offsets"]["VisualEngineToDataModel2"] = json!(512);
        let offsets = flatten(&feed).unwrap();
        assert_eq!((offsets["StringLength"], offsets["VisualEngineToDataModel2"]), (24, 512));
    }

    #[test]
    fn flatten_reads_hex_and_decimal_strings() {
        let feed = json!({ "offsets": { "FakeDataModelPointer": "0x7A8F908", "Name": "176", "Parent": "0X70", "Children": "seven", "Unknown": 5 } });
        let offsets = flatten(&feed).unwrap();
        assert_eq!(offsets["FakeDataModelPointer"], 0x7A8_F908);
        assert_eq!(offsets["Name"], 176);
        assert_eq!(offsets["Parent"], 0x70);
        assert!(!offsets.contains_key("Children"));
        assert!(!offsets.contains_key("Unknown"));
    }

    #[test]
    fn flatten_needs_the_data_model_pointer() {
        let feed = json!({ "version": BUILD, "offsets": { "Name": 176 } });
        assert_eq!(flatten(&feed).unwrap_err(), "FakeDataModelPointer missing from offsets");
        assert_eq!(flatten(&json!({ "version": BUILD })).unwrap_err(), "no 'offsets' section");
        assert!(flatten(&Value::Null).is_err());
    }

    #[test]
    fn fixture_is_synthetic_and_flattens() {
        let fixture = bundled();
        assert_eq!(feed_version(&fixture), Some(FIXTURE_BUILD));
        assert_eq!(feed_source(&fixture), Some("fixture"));
        let offsets = flatten(&fixture).unwrap();
        for (index, key) in KEYS.iter().enumerate().filter(|(_, key)| !["NameContainer", "StringLength", "VisualEngineToDataModel2"].contains(key)) {
            assert_eq!(offsets[*key], 4096 + 8 * (index + 1), "{key}");
        }
        assert_eq!(offsets["FakeDataModelPointer"], 4104);
        assert_eq!(offsets["PrimitivePosition"], 4328);
        assert_eq!(offsets["VisualEngineToDataModel2"], 4136);
        assert_eq!(offsets["StringLength"], 16);
        assert!(!offsets.contains_key("NameContainer"));
        assert!(fixture["offsets"].get("StringLength").is_none());
    }

    #[test]
    fn choose_prefers_the_download() {
        let choice = choose(BUILD, sources(Fetch::Downloaded(feed_for(BUILD)), Some(feed_for(BUILD)), Value::Null));
        assert_eq!(origin_of(&choice), Some(Origin::Api));
    }

    #[test]
    fn choose_refuses_a_download_for_another_build() {
        let choice = choose(BUILD, sources(Fetch::Downloaded(feed_for(OTHER_BUILD)), None, Value::Null));
        assert!(matches!(&choice, Choice::Offline(reason) if reason.contains(OTHER_BUILD)), "{choice:?}");
        let choice = choose(BUILD, sources(Fetch::Downloaded(feed_for(OTHER_BUILD)), Some(feed_for(BUILD)), Value::Null));
        assert_eq!(origin_of(&choice), Some(Origin::Saved));
    }

    #[test]
    fn choose_names_an_unknown_build_when_the_download_has_no_version() {
        let choice = choose(BUILD, sources(Fetch::Downloaded(json!({ "offsets": {} })), None, Value::Null));
        assert!(matches!(&choice, Choice::Offline(reason) if reason == "the API answered for build unknown"), "{choice:?}");
    }

    #[test]
    fn given_a_channel_build_when_the_public_build_feed_is_borrowed_then_it_is_used_for_that_build() {
        let feed = borrowed(feed_for(OTHER_BUILD), BUILD, OTHER_BUILD);
        assert_eq!(feed_borrowed_from(&feed), Some(OTHER_BUILD));
        let choice = choose(BUILD, sources(Fetch::Downloaded(feed), None, Value::Null));
        assert_eq!(origin_of(&choice), Some(Origin::Api));
    }

    #[test]
    fn given_roblox_client_version_answer_when_read_then_the_public_build_is_its_upload_name() {
        let body = json!({ "version": "0.751.0.7511594", "clientVersionUpload": "version-43c2aca1168645f1" });
        assert_eq!(public_build(&body), Some("version-43c2aca1168645f1"));
        assert_eq!(public_build(&json!({ "clientVersionUpload": "../etc" })), None);
        assert_eq!(public_build(&json!({ "errors": [] })), None);
    }

    /// Asks the real sites: run with `cargo test -- --ignored live_`.
    #[test]
    #[ignore = "asks the real offsets sites and Roblox"]
    fn live_a_build_no_site_lists_borrows_the_public_build() {
        let options = SourceOptions { custom_url: String::new(), openmacro: true, rejected: Vec::new() };
        let Fetch::Downloaded(feed) = fetch_with("version-00000000deadbeef", &options) else { panic!("no feed") };
        assert_eq!(feed_version(&feed), Some("version-00000000deadbeef"));
        assert!(feed_borrowed_from(&feed).is_some());
        assert!(flatten(&feed).is_ok());
    }

    #[test]
    fn given_an_ordinary_feed_when_asked_then_it_was_not_borrowed() {
        assert_eq!(feed_borrowed_from(&feed_for(BUILD)), None);
        assert!(!crate::process::is_build_name(UNKNOWN_BUILD));
    }

    #[test]
    fn choose_falls_back_when_the_download_does_not_flatten() {
        let empty = json!({ "version": BUILD, "offsets": {} });
        let choice = choose(BUILD, sources(Fetch::Downloaded(empty.clone()), Some(feed_for(BUILD)), Value::Null));
        assert_eq!(origin_of(&choice), Some(Origin::Saved));
        let choice = choose(BUILD, sources(Fetch::Downloaded(empty), None, Value::Null));
        assert!(matches!(&choice, Choice::Offline(reason) if reason == "FakeDataModelPointer missing from offsets"), "{choice:?}");
    }

    #[test]
    fn choose_uses_the_bundled_feed_after_a_saved_copy_for_another_build() {
        let unreachable = || Fetch::Unreachable("timed out".into());
        let choice = choose(FIXTURE_BUILD, sources(unreachable(), Some(feed_for(OTHER_BUILD)), bundled()));
        assert_eq!(origin_of(&choice), Some(Origin::Bundled));
        let choice = choose(BUILD, sources(unreachable(), Some(feed_for(OTHER_BUILD)), bundled()));
        assert!(matches!(choice, Choice::Offline(_)), "{choice:?}");
    }

    #[test]
    fn choose_uses_the_bundled_feed_without_a_saved_copy() {
        let choice = choose(FIXTURE_BUILD, sources(Fetch::Unreachable("timed out".into()), None, bundled()));
        assert_eq!(origin_of(&choice), Some(Origin::Bundled));
    }

    #[test]
    fn choose_waits_when_the_build_is_not_published() {
        let choice = choose(BUILD, sources(Fetch::NotPublished, Some(feed_for(OTHER_BUILD)), bundled()));
        assert!(matches!(choice, Choice::WaitingForBuild), "{choice:?}");
    }

    #[test]
    fn choose_is_offline_with_the_fetch_reason() {
        let choice = choose(BUILD, sources(Fetch::Unreachable("timed out".into()), None, Value::Null));
        assert!(matches!(&choice, Choice::Offline(reason) if reason == "timed out"), "{choice:?}");
    }

    #[test]
    fn saved_feed_reads_back_the_same() {
        let path = temp_file("roundtrip");
        assert_eq!(read_at(&path), None);
        save_at(&path, &feed_for(BUILD)).unwrap();
        assert_eq!(read_at(&path), Some(feed_for(BUILD)));
        assert!(!path.with_file_name("offsets.json.tmp").exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn saving_replaces_an_older_copy() {
        let path = temp_file("replace");
        save_at(&path, &feed_for(OTHER_BUILD)).unwrap();
        save_at(&path, &feed_for(BUILD)).unwrap();
        assert_eq!(read_at(&path), Some(feed_for(BUILD)));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_saved_file_that_is_not_json_is_no_copy() {
        let path = temp_file("garbage");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not json").unwrap();
        assert_eq!(read_at(&path), None);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn offsets_line_has_the_exact_texts() {
        let build = || "version-abc".to_string();
        let lines = [
            (OffsetsStatus::Unknown, "Offsets not checked yet"),
            (OffsetsStatus::Fetching { build: build() }, "Fetching offsets for build version-abc"),
            (OffsetsStatus::Ok { build: build(), origin: Origin::Api }, "Offsets ok for build version-abc (downloaded)"),
            (OffsetsStatus::WaitingForBuild { build: build() }, "Waiting for offsets for new Roblox build version-abc"),
            (OffsetsStatus::Offline { build: build() }, "Offline: could not get offsets for build version-abc"),
            (OffsetsStatus::Checking { build: build() }, "Checking offsets for build version-abc against Roblox"),
            (OffsetsStatus::DontFit { build: build() }, "Offsets for build version-abc do not work in this Roblox"),
        ];
        for (status, text) in lines {
            assert_eq!(offsets_line(&status), text);
        }
    }

    #[test]
    fn origin_labels_say_where_the_offsets_came_from() {
        assert_eq!(Origin::Api.label(), "downloaded");
        assert_eq!(Origin::Saved.label(), "saved copy");
        assert_eq!(Origin::Bundled.label(), "bundled copy");
    }

    #[test]
    fn a_flat_file_becomes_a_normalised_feed() {
        let body = json!({
            "RobloxVersion": BUILD, "ByfronVersion": "???", "FakeDataModelPointer": "0x5000", "FakeDataModelToDataModel": "0x1C0",
            "Dimensions": "0x700", "viewmatrix": "0x120", "TextLabelText": "0xA00", "FrameVisible": "0x5B0", "FramePositionX": "0x510",
            "FrameSizeX": "0x530", "Primitive": "0x140", "Position": "0xE0", "RequireBypass": "0x0", "Health": "0x190"
        });
        let feed = normalise(&body, "0x67").unwrap();
        assert_eq!((feed_version(&feed), feed_source(&feed)), (Some(BUILD), Some("0x67")));
        let expected = json!({
            "FakeDataModelPointer": 0x5000, "FakeDataModelToDataModel": 0x1C0, "ViewportDimensions": 0x700, "ViewMatrix": 0x120, "Text": 0xA00,
            "Visible": 0x5B0, "Position": 0x510, "Size": 0x530, "PartPrimitive": 0x140, "PrimitivePosition": 0xE0
        });
        assert_eq!(feed["offsets"], expected);
        assert!(flatten(&feed).is_ok());
    }

    #[test]
    fn a_file_grouped_by_class_becomes_a_normalised_feed() {
        let body = json!({
            "Roblox Version": BUILD, "Total Offsets": 9,
            "Offsets": {
                "FakeDataModel": { "Pointer": 20480, "RealDataModel": 448 },
                "VisualEngine": { "Pointer": 24576, "Dimensions": 1792, "ViewMatrix": 288, "FakeDataModel": 1600 },
                "Player": { "LocalPlayer": 280, "UserId": 700 },
                "Instance": { "Name": 104, "ChildrenStart": 112, "ChildrenEnd": 8, "ClassName": 8 },
                "Misc": { "StringLength": 16, "Value": 160 },
                "GuiObject": { "ScreenGui_Enabled": 608, "Text": 2616 },
                "BasePart": { "Primitive": 376 },
                "Primitive": { "Position": 212 },
                "ScriptContext": { "RequireBypass": 0 }
            }
        });
        let feed = normalise(&body, "imtheo").unwrap();
        assert_eq!((feed_version(&feed), feed_source(&feed)), (Some(BUILD), Some("imtheo")));
        let expected = json!({
            "FakeDataModelPointer": 20480, "FakeDataModelToDataModel": 448, "VisualEnginePointer": 24576, "VisualEngineToDataModel1": 1600,
            "ViewportDimensions": 1792, "ViewMatrix": 288, "LocalPlayer": 280, "Name": 104, "ClassDescriptorToClassName": 8, "Children": 112,
            "StringLength": 16, "Value": 160, "Text": 2616, "ScreenGuiEnabled": 608, "PartPrimitive": 376, "PrimitivePosition": 212
        });
        assert_eq!(feed["offsets"], expected);
    }

    #[test]
    fn the_other_spellings_of_a_grouped_file_are_read_too() {
        let with_metadata = json!({
            "metadata": { "roblox_version": BUILD },
            "offsets": { "FakeDataModel": { "Pointer": 20480 }, "Players": { "LocalPlayer": 304 }, "Value": { "Value": 208 }, "TextLabel": { "Text": 2656, "TextColor3": 3696 } }
        });
        let feed = normalise(&with_metadata, "0x67").unwrap();
        assert_eq!(feed_version(&feed), Some(BUILD));
        assert_eq!(feed["offsets"], json!({ "FakeDataModelPointer": 20480, "LocalPlayer": 304, "Value": 208, "Text": 2656, "TextColor3": 3696 }));
        let api_answer = json!({ "version": BUILD, "source": "elsewhere", "offsets": { "FakeDataModel": { "Pointer": 20480 }, "GuiObject": { "Text": 2616 }, "TextLabel": { "Text": 1 } } });
        let feed = normalise(&api_answer, "openmacro").unwrap();
        assert_eq!((feed_version(&feed), feed_source(&feed)), (Some(BUILD), Some("openmacro")));
        assert_eq!(feed["offsets"], json!({ "FakeDataModelPointer": 20480, "Text": 2616 }));
    }

    #[test]
    fn a_normalised_body_is_kept_and_renamed_to_its_source() {
        let mut body = feed_for(BUILD);
        body["offsets"]["Name"] = json!("0xB0");
        body["offsets"]["Health"] = json!(400);
        let feed = normalise(&body, "custom").unwrap();
        assert_eq!((feed_version(&feed), feed_source(&feed)), (Some(BUILD), Some("custom")));
        assert_eq!(feed["offsets"], json!({ "FakeDataModelPointer": 4096, "FakeDataModelToDataModel": 448, "Name": 176 }));
    }

    #[test]
    fn a_body_without_the_required_key_is_no_feed() {
        assert!(normalise(&json!({ "RobloxVersion": BUILD, "Name": "0xB0" }), "0x67").is_none());
        assert!(normalise(&json!({ "error": "Could not find offsets for this version!" }), "imtheo").is_none());
        assert!(normalise(&json!([1, 2, 3]), "custom").is_none());
    }

    #[test]
    fn judge_wants_the_build_that_was_asked_for() {
        assert!(matches!(judge(&feed_for(BUILD), "custom", BUILD), Outcome::Feed(_)));
        let other = judge(&feed_for(OTHER_BUILD), "custom", BUILD);
        assert!(matches!(&other, Outcome::Failed(why) if why.contains(OTHER_BUILD)), "{other:?}");
        let empty = judge(&json!({}), "custom", BUILD);
        assert!(matches!(&empty, Outcome::Failed(why) if why.contains("FakeDataModelPointer")), "{empty:?}");
    }

    #[test]
    fn an_index_lists_its_builds() {
        let index = json!({ "versions": [OTHER_BUILD, BUILD] });
        assert!(index_lists(&index, BUILD));
        assert!(!index_lists(&index, FIXTURE_BUILD));
        assert!(!index_lists(&json!({ "versions": "none" }), BUILD));
    }

    #[test]
    fn sources_are_asked_in_order_and_only_when_switched_on() {
        assert_eq!(enabled(&SourceOptions::default()), [Source::Vault, Source::Imtheo]);
        let all = SourceOptions { custom_url: "https://example.invalid/{version}.json".into(), openmacro: true, rejected: Vec::new() };
        assert_eq!(enabled(&all), [Source::Custom, Source::Vault, Source::Imtheo, Source::OpenMacro]);
        let some = SourceOptions { rejected: vec!["0x67".into(), "custom".into()], ..all };
        assert_eq!(enabled(&some), [Source::Imtheo, Source::OpenMacro]);
        assert_eq!(Source::ALL.map(Source::id), ["custom", "0x67", "imtheo", "openmacro"]);
    }

    #[test]
    fn fetch_with_every_source_rejected_is_unreachable() {
        let options = SourceOptions { rejected: vec!["0x67".into(), "imtheo".into()], ..SourceOptions::default() };
        let fetched = fetch_with(BUILD, &options);
        assert!(matches!(&fetched, Fetch::Unreachable(reason) if reason == "no offsets source is enabled"), "{fetched:?}");
    }

    #[test]
    fn the_first_feed_wins_and_later_sources_are_not_asked() {
        let mut asked = 0;
        let outcomes = [Outcome::Failed("a: down".into()), Outcome::NotPublished, Outcome::Feed(feed_for(BUILD)), Outcome::Feed(feed_for(OTHER_BUILD))];
        let fetched = combine(outcomes.into_iter().inspect(|_| asked += 1));
        assert!(matches!(&fetched, Fetch::Downloaded(feed) if feed_version(feed) == Some(BUILD)), "{fetched:?}");
        assert_eq!(asked, 3);
    }

    #[test]
    fn not_published_beats_a_failure() {
        let fetched = combine([Outcome::Failed("a: down".into()), Outcome::NotPublished, Outcome::Failed("c: down".into())]);
        assert!(matches!(fetched, Fetch::NotPublished), "{fetched:?}");
    }

    #[test]
    fn only_failures_give_the_last_reason() {
        let fetched = combine([Outcome::Failed("a: down".into()), Outcome::Failed("c: timed out".into())]);
        assert!(matches!(&fetched, Fetch::Unreachable(reason) if reason == "c: timed out"), "{fetched:?}");
        let fetched = combine([]);
        assert!(matches!(&fetched, Fetch::Unreachable(reason) if reason == "no offsets source is enabled"), "{fetched:?}");
    }

    /// Asks each public source by itself and prints what it answers. Needs the network, so it only runs on request:
    /// `FISCH_MACRO_LIVE_BUILD=version-... cargo test live_sources -- --ignored --nocapture`.
    #[test]
    #[ignore = "asks the public offsets sources over the network"]
    fn live_sources_answer_for_a_build() {
        let build = std::env::var("FISCH_MACRO_LIVE_BUILD").expect("set FISCH_MACRO_LIVE_BUILD to a Roblox build name");
        for source in [Source::Vault, Source::Imtheo, Source::OpenMacro] {
            let rejected = Source::ALL.into_iter().filter(|&other| other != source).map(|other| other.id().to_string()).collect();
            let fetched = fetch_with(&build, &SourceOptions { custom_url: String::new(), openmacro: true, rejected });
            match fetched {
                Fetch::Downloaded(feed) => println!("{}: {feed}", source.id()),
                other => println!("{}: {other:?}", source.id()),
            }
        }
    }
}

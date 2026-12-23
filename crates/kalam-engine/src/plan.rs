//! Which engine is asked, in which order, with which model and hints.
use crate::context::Context;
use crate::health::Why;
use crate::live::proto::{Setup, MAX_SOURCE_TEXT};
use crate::{ids, EngineConfig, EngineHealth};
use kalam_core::settings::Dialect;
use kalam_core::{FailReason, JobKind, Mode, Settings};
use tokio::time::Instant;

/// Tried in this order unless the settings say otherwise. A second company comes before the third Google model: when
/// Google is short of capacity, usually all its models are.
const ORDER: [&str; 6] =
    [ids::GEMINI_LIVE, ids::GEMINI_CLIP, ids::ELEVENLABS, ids::GEMINI_FLASH, ids::GROQ, ids::LOCAL];

struct Spec {
    id: &'static str,
    /// Name of its key; None = needs none.
    provider: Option<&'static str>,
    models: &'static [&'static str],
    /// The other models are candidates of their own. Otherwise they only stand in when the first is gone.
    all_models: bool,
}

const SPECS: [Spec; 6] = [
    Spec {
        id: ids::GEMINI_LIVE,
        provider: Some("gemini"),
        models: &["gemini-transcribe-live-1", "gemini-3.5-transcribe-live"],
        all_models: false,
    },
    Spec { id: ids::GEMINI_CLIP, provider: Some("gemini"), models: &["gemini-transcribe-1"], all_models: false },
    Spec {
        id: ids::GEMINI_FLASH,
        provider: Some("gemini"),
        models: &["gemini-3.5-flash-lite", "gemini-3.1-flash-lite"],
        all_models: true,
    },
    Spec { id: ids::ELEVENLABS, provider: Some("elevenlabs"), models: &["scribe_v3", "scribe_v2"], all_models: false },
    Spec {
        id: ids::GROQ,
        provider: Some("groq"),
        models: &["whisper-large-v3-turbo", "whisper-large-v3"],
        all_models: false,
    },
    Spec { id: ids::LOCAL, provider: None, models: &["cohere-transcribe-2.0-nano"], all_models: false },
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub engine: &'static str,
    pub model: String,
}

impl Candidate {
    pub fn is_live(&self) -> bool {
        self.engine == ids::GEMINI_LIVE
    }

    pub fn is_local(&self) -> bool {
        self.engine == ids::LOCAL
    }

    /// Goes to the same servers as `other`.
    pub fn same_host(&self, other: &Candidate) -> bool {
        provider(self.engine) == provider(other.engine)
    }
}

pub(crate) fn provider(engine: &str) -> Option<&'static str> {
    SPECS.iter().find(|s| s.id == engine)?.provider
}

fn order(settings: &Settings) -> Vec<&'static Spec> {
    let find = |id: &str| SPECS.iter().find(|s| s.id == id);
    let mut wanted: Vec<&Spec> = Vec::new();
    for spec in settings.engine_order.iter().filter_map(|id| find(id)) {
        if !wanted.iter().any(|w| w.id == spec.id) {
            wanted.push(spec);
        }
    }
    if wanted.is_empty() {
        wanted = ORDER.iter().filter_map(|id| find(id)).collect();
    }
    wanted
}

/// `extra.models` in the settings file can replace the model names, so a retired model needs no new Kalam:
/// `{"models": {"gemini-clip": ["gemini-transcribe-2"]}}`.
fn models(spec: &Spec, settings: &Settings) -> Vec<String> {
    let own: Vec<String> = settings.extra.get("models").and_then(|m| m[spec.id].as_array()).map_or_else(Vec::new, |list| {
        list.iter().filter_map(|m| m.as_str()).filter(|m| !m.is_empty()).map(String::from).collect()
    });
    if own.is_empty() { spec.models.iter().map(|m| m.to_string()).collect() } else { own }
}

fn can_do(engine: &str, kind: JobKind, source_text: Option<&str>) -> bool {
    match (kind, engine) {
        (JobKind::Dictate(_), _) => true,
        // Live can always write down the instruction for the flash models.
        (JobKind::EditSelection, ids::GEMINI_LIVE | ids::GEMINI_FLASH) => true,
        (JobKind::EditSelection, ids::GEMINI_CLIP) => fits_source_field(source_text),
        _ => false,
    }
}

/// Whether the selected text can be edited by the transcription models themselves.
pub(crate) fn fits_source_field(source_text: Option<&str>) -> bool {
    source_text.is_some_and(|t| !t.is_empty() && t.len() <= MAX_SOURCE_TEXT)
}

/// What can be asked now, best first, and why the rest cannot.
pub(crate) struct Plan {
    pub ready: Vec<Candidate>,
    blocked: Vec<(Why, Instant)>,
    keys: usize,
}

/// `whole_clip`: the recording exists already, so streaming it at a few times real speed is the last resort, not the first.
pub(crate) fn plan(cx: &Context, config: &EngineConfig, kind: JobKind, source_text: Option<&str>, whole_clip: bool) -> Plan {
    let health = cx.health.borrow();
    let mut plan = Plan { ready: vec![], blocked: vec![], keys: 0 };
    let (mut late, mut shaky) = (vec![], vec![]);
    for spec in order(&config.settings).into_iter().filter(|s| can_do(s.id, kind, source_text)) {
        let usable = match spec.provider {
            Some(provider) => config.keys.get(provider).is_some(),
            None => cx.local_ready().is_some(),
        };
        if !usable {
            continue;
        }
        plan.keys += 1;
        for model in models(spec, &config.settings) {
            let pause = health.pause(&model);
            let candidate = Candidate { engine: spec.id, model };
            match pause {
                Some(p) if p.why == Why::Trouble => shaky.push(candidate),
                Some(p) => {
                    plan.blocked.push((p.why, p.until));
                    // A stand-in only helps when the model is gone, not when the account is at its limit.
                    if spec.all_models || p.why == Why::Gone { continue } else { break }
                }
                None if whole_clip && candidate.is_live() => late.push(candidate),
                None => plan.ready.push(candidate),
            }
            if !spec.all_models {
                break;
            }
        }
    }
    // Without internet only the offline engine makes sense, but the others are still tried in case it is back.
    if cx.offline.get() {
        plan.ready.sort_by_key(|c| !c.is_local());
    }
    let local_last = plan.ready.iter().position(Candidate::is_local).filter(|_| !cx.offline.get());
    let at = local_last.unwrap_or(plan.ready.len());
    plan.ready.splice(at..at, late);
    plan.ready.extend(shaky);
    plan
}

impl Plan {
    /// Why nobody could be asked at all.
    pub fn reason(&self) -> FailReason {
        let now = Instant::now();
        let limited = self.blocked.iter().filter(|(why, _)| *why == Why::Limited).map(|(_, until)| *until).min();
        if self.keys == 0 {
            FailReason::NoApiKey
        } else if let Some(until) = limited {
            FailReason::RateLimited(u32::try_from((until - now).as_secs() + 1).unwrap_or(u32::MAX))
        } else if self.blocked.iter().any(|(why, _)| *why == Why::BadKey) {
            FailReason::BadApiKey
        } else {
            FailReason::Server("none of the models is available any more".into())
        }
    }
}

/// How a transcription model is to be asked for this kind of job.
pub(crate) fn setup(model: &str, kind: JobKind, source_text: Option<&str>, settings: &Settings) -> Setup {
    let source_text = source_text.filter(|t| kind == JobKind::EditSelection && fits_source_field(Some(t)));
    let smart = matches!(kind, JobKind::Dictate(Mode::Smart | Mode::Rewrite)) || source_text.is_some();
    // Cleaning plus a word list once turned "the second one" into the second word of the list.
    let with_words = !smart || settings.extra.get("smart_vocabulary").and_then(|v| v.as_bool()) == Some(true);
    let mut vocabulary: Vec<String> = Vec::new();
    for word in settings.vocabulary.iter().map(|w| w.trim()).filter(|w| with_words && !w.is_empty()) {
        if !vocabulary.iter().any(|v| v == word) {
            vocabulary.push(word.to_string());
        }
    }
    Setup {
        model: model.to_string(),
        smart,
        languages: languages(settings.dialect),
        vocabulary,
        source_text: source_text.map(String::from),
    }
}

fn languages(dialect: Dialect) -> Vec<&'static str> {
    match dialect {
        Dialect::Egyptian => vec!["ar-EG", "en-US"],
        Dialect::Gulf => vec!["ar-SA", "en-US"],
        Dialect::Levantine => vec!["ar-LB", "en-US"],
        Dialect::Msa => vec!["ar", "en-US"],
        Dialect::Auto => vec![],
    }
}

/// One line per engine for the settings page.
pub(crate) fn health_report(cx: &Context) -> Vec<EngineHealth> {
    let (config, health) = (cx.config.borrow().clone(), cx.health.borrow());
    let now = Instant::now();
    let mut shown = order(&config.settings);
    // The ones the user took out of the order come last, so the page can offer them again.
    shown.extend(SPECS.iter().filter(|s| !order(&config.settings).iter().any(|o| o.id == s.id)));
    let rows = shown.into_iter().map(|spec| {
        let models = models(spec, &config.settings);
        let paused = |m: &String| health.pause(m).is_some_and(|p| spec.all_models || p.why == Why::Gone);
        let model = models.iter().find(|m| !paused(m)).or(models.first()).cloned().unwrap_or_default();
        EngineHealth {
            engine: spec.id.into(),
            has_key: spec.provider.map_or_else(|| cx.local_ready().is_some(), |p| config.keys.get(p).is_some()),
            cooldown_secs: health.pause(&model).map_or(0, |p| u32::try_from((p.until - now).as_secs() + 1).unwrap_or(u32::MAX)),
            p50_ms: health.rough_percentile(&model, 0.5),
            p90_ms: health.rough_percentile(&model, 0.9),
            last_error: health.last_error(&model),
            model,
        }
    });
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::{EngineError, Quota};
    use crate::tuning::Tuning;
    use crate::{Endpoints, Keys};
    use std::sync::Arc;
    use std::time::Duration;

    fn context(order: &[&str], keys: &[&str]) -> Context {
        let settings = Settings { engine_order: order.iter().map(|s| s.to_string()).collect(), ..Settings::default() };
        let keys = Keys(keys.iter().map(|k| (k.to_string(), "k".to_string())).collect());
        let config = EngineConfig { settings, keys, endpoints: Endpoints::default(), local_dir: Default::default() };
        Context::new(config, Tuning::default(), None, Arc::new(|_| {})).unwrap()
    }

    fn names(cx: &Context, kind: JobKind, whole: bool) -> Vec<String> {
        let config = cx.config.borrow().clone();
        plan(cx, &config, kind, Some("text"), whole).ready.into_iter().map(|c| c.model).collect()
    }

    const SMART: JobKind = JobKind::Dictate(Mode::Smart);

    #[test]
    fn engines_without_a_key_are_skipped() {
        let google = ["gemini-transcribe-live-1", "gemini-transcribe-1", "gemini-3.5-flash-lite", "gemini-3.1-flash-lite"];
        assert_eq!(names(&context(&[], &["gemini"]), SMART, false), google);
        assert_eq!(names(&context(&[], &["groq", "elevenlabs"]), SMART, false), ["scribe_v3", "whisper-large-v3-turbo"]);
        let none = context(&[], &[]);
        assert_eq!(plan(&none, &none.config.borrow(), SMART, None, false).reason(), FailReason::NoApiKey);
    }

    #[test]
    fn the_users_order_counts_and_nonsense_in_it_does_not() {
        let cx = context(&["groq", "what", "gemini-clip", "groq"], &["gemini", "groq"]);
        assert_eq!(names(&cx, SMART, false), ["whisper-large-v3-turbo", "gemini-transcribe-1"]);
        assert_eq!(names(&context(&["what"], &["groq"]), SMART, false), ["whisper-large-v3-turbo"]);
    }

    #[test]
    fn a_saved_recording_is_streamed_only_as_a_last_resort() {
        let cx = context(&[], &["gemini"]);
        assert_eq!(names(&cx, SMART, true).last().unwrap(), "gemini-transcribe-live-1");
    }

    #[test]
    fn a_retired_model_is_replaced_and_a_shaky_one_goes_last() {
        let cx = context(&[], &["gemini"]);
        cx.note_failure("gemini-transcribe-live-1", &EngineError::ModelGone("404".into()));
        cx.note_failure("gemini-transcribe-1", &EngineError::Server("503".into()));
        cx.note_failure("gemini-transcribe-1", &EngineError::Server("503".into()));
        let expected = ["gemini-3.5-transcribe-live", "gemini-3.5-flash-lite", "gemini-3.1-flash-lite", "gemini-transcribe-1"];
        assert_eq!(names(&cx, SMART, false), expected);
        let report = health_report(&cx);
        assert_eq!(report[0].model, "gemini-3.5-transcribe-live");
        assert_eq!((report[1].cooldown_secs, report[2].has_key), (15, false));
    }

    #[test]
    fn the_reason_says_when_to_come_back() {
        let cx = context(&["gemini-clip", "groq"], &["gemini", "groq"]);
        let limited = |s| EngineError::RateLimited {
            per_day: false,
            retry: Some(Duration::from_secs(s)),
            quota: Quota::default(),
            message: String::new(),
        };
        cx.note_failure("gemini-transcribe-1", &limited(40));
        cx.note_failure("whisper-large-v3-turbo", &limited(20));
        let plan = plan(&cx, &cx.config.borrow(), SMART, None, false);
        assert!(plan.ready.is_empty());
        assert_eq!(plan.reason(), FailReason::RateLimited(20));
    }

    #[test]
    fn own_model_names_from_the_settings_file() {
        let cx = context(&[], &["gemini"]);
        let mut config = (**cx.config.borrow()).clone();
        config.settings.extra.insert("models".into(), serde_json::json!({"gemini-clip": ["new-one"], "gemini-flash": "x"}));
        let models: Vec<_> = plan(&cx, &config, SMART, None, false).ready.into_iter().map(|c| c.model).collect();
        assert_eq!(models[1..3], ["new-one", "gemini-3.5-flash-lite"]);
    }

    #[test]
    fn words_go_along_only_when_nothing_is_cleaned() {
        let mut settings = Settings::default();
        assert!(setup("m", SMART, None, &settings).vocabulary.is_empty());
        assert_eq!(setup("m", JobKind::Dictate(Mode::Exact), None, &settings).vocabulary.len(), 5);
        settings.extra.insert("smart_vocabulary".into(), true.into());
        assert_eq!(setup("m", SMART, None, &settings).vocabulary.len(), 5);
    }

    #[test]
    fn long_selections_are_edited_by_the_flash_models() {
        let cx = context(&[], &["gemini", "groq"]);
        assert_eq!(names(&cx, JobKind::EditSelection, false).len(), 4);
        let long = "x".repeat(MAX_SOURCE_TEXT + 1);
        let plan = plan(&cx, &cx.config.borrow(), JobKind::EditSelection, Some(&long), false);
        assert!(!plan.ready.iter().any(|c| c.engine == ids::GEMINI_CLIP));
        let setup = setup("m", JobKind::EditSelection, Some(&long), &Settings::default());
        assert!(!setup.smart && setup.source_text.is_none());
    }
}

//! Operator log output: compact text or newline-delimited JSON on stdout.
//!
//! `RUST_LOG` filters what is written, defaulting to `info`, and
//! `GRID_LOG_FORMAT` picks `text` (the default) or `json`. Both are parsed
//! strictly: a value the operator cannot read stops startup rather than
//! dropping directives and logging something other than what was asked for.
//!
//! JSON lines carry an event's own fields, flattened, and never the fields of
//! the spans around it, so a value recorded on a span cannot reach a log line
//! by way of an unrelated event. Collection and retention belong to the
//! platform reading stdout; nothing here exports logs over the network.

use std::{env, fmt};

use tracing::Subscriber;
use tracing_subscriber::{
    EnvFilter,
    filter::{LevelFilter, ParseError},
    fmt::MakeWriter,
    util::{SubscriberInitExt as _, TryInitError},
};

/// Environment variable naming the log format.
pub const FORMAT_ENV: &str = "GRID_LOG_FORMAT";

/// Environment variable holding the log filter directives.
pub const FILTER_ENV: &str = "RUST_LOG";

/// The `component` field on the operator's own routing-state events.
pub const COMPONENT: &str = "operator";

/// The `event` value logged once the operator has read its configuration.
pub const OPERATOR_STARTED: &str = "operator_started";

/// The `event` value for an overlay envelope the operator rendered for a gateway.
pub const OVERLAY_RENDERED: &str = "overlay_rendered";

/// The `event` value for an overlay `ConfigMap` the operator applied or found current.
pub const OVERLAY_DISTRIBUTED: &str = "overlay_distributed";

/// The `reason_code` for an overlay envelope the operator could not build.
pub const REASON_RENDER_FAILED: &str = "render_failed";

/// How log lines are written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LogFormat {
    /// One compact, human-readable line per event.
    #[default]
    Text,
    /// One JSON object per line, for a log collector.
    Json,
}

impl LogFormat {
    /// Reads a `GRID_LOG_FORMAT` value. Unset or empty means [`LogFormat::Text`].
    ///
    /// # Errors
    ///
    /// [`LogConfigError::Format`] for anything but `text` or `json`.
    pub fn parse(value: Option<&str>) -> Result<Self, LogConfigError> {
        match value.map(str::trim).unwrap_or_default() {
            "" | "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            other => Err(LogConfigError::Format(other.to_owned())),
        }
    }
}

impl fmt::Display for LogFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text => "text",
            Self::Json => "json",
        })
    }
}

/// A log setting the operator could not read.
#[derive(Debug, thiserror::Error)]
pub enum LogConfigError {
    /// `GRID_LOG_FORMAT` named no known format.
    #[error("{FORMAT_ENV} must be text or json, not {0:?}")]
    Format(String),
    /// `RUST_LOG` held a directive that does not parse.
    #[error("{FILTER_ENV} is not a valid filter: {0}")]
    Filter(#[from] ParseError),
    /// A variable was set but is not UTF-8.
    #[error("{0} is not valid UTF-8")]
    NotUnicode(&'static str),
}

/// The operator's log format and filter, read once at startup.
#[derive(Debug)]
pub struct LogConfig {
    /// How lines are written.
    format: LogFormat,
    /// Which events are written.
    filter: EnvFilter,
}

impl LogConfig {
    /// Builds a configuration from a format and a filter value. Unset or
    /// empty filters default to `info`.
    ///
    /// # Errors
    ///
    /// [`LogConfigError`] when either value does not parse; no directive is
    /// silently dropped.
    pub fn from_values(format: Option<&str>, filter: Option<&str>) -> Result<Self, LogConfigError> {
        let format = LogFormat::parse(format)?;
        let filter = EnvFilter::builder()
            .with_default_directive(LevelFilter::INFO.into())
            .parse(filter.map(str::trim).unwrap_or_default())?;
        Ok(Self { format, filter })
    }

    /// Reads [`FORMAT_ENV`] and [`FILTER_ENV`] from the environment.
    ///
    /// # Errors
    ///
    /// [`LogConfigError`] when either is set to a value that does not parse.
    pub fn from_env() -> Result<Self, LogConfigError> {
        let format = read_env(FORMAT_ENV)?;
        let filter = read_env(FILTER_ENV)?;
        Self::from_values(format.as_deref(), filter.as_deref())
    }

    /// The format lines are written in.
    #[must_use]
    pub const fn format(&self) -> LogFormat {
        self.format
    }

    /// A subscriber writing to `writer` in this configuration.
    #[must_use]
    pub fn subscriber<W>(self, writer: W) -> Box<dyn Subscriber + Send + Sync>
    where
        W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
    {
        let builder = tracing_subscriber::fmt()
            .with_writer(writer)
            .with_env_filter(self.filter);
        match self.format {
            LogFormat::Text => Box::new(builder.compact().finish()),
            LogFormat::Json => Box::new(
                builder
                    .json()
                    .with_ansi(false)
                    .flatten_event(true)
                    .with_current_span(false)
                    .with_span_list(false)
                    .finish(),
            ),
        }
    }

    /// Installs this configuration as the process-wide subscriber, writing to stdout.
    ///
    /// # Errors
    ///
    /// [`TryInitError`] when a subscriber is already installed.
    pub fn init(self) -> Result<(), TryInitError> {
        self.subscriber(std::io::stdout).try_init()
    }
}

/// An environment variable's value, `None` when unset.
fn read_env(name: &'static str) -> Result<Option<String>, LogConfigError> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(LogConfigError::NotUnicode(name)),
    }
}

/// Logs [`OPERATOR_STARTED`] with the site this operator serves, when known.
///
/// Only bounded fields are recorded: the event name, the component, and the
/// site name the operator was configured with.
pub fn operator_started(site: Option<&str>) {
    if let Some(site) = site {
        tracing::info!(
            event = OPERATOR_STARTED,
            component = COMPONENT,
            site,
            "operator started"
        );
    } else {
        tracing::info!(event = OPERATOR_STARTED, component = COMPONENT, "operator started");
    }
}

/// Logs [`OVERLAY_RENDERED`] at DEBUG: rendering runs on every reconcile, so a
/// render alone is routine detail. Distribution logs the transition.
pub fn overlay_rendered(overlay_revision: &str) {
    tracing::debug!(
        event = OVERLAY_RENDERED,
        component = COMPONENT,
        result = "rendered",
        overlay_revision,
        "overlay rendered"
    );
}

/// Logs [`OVERLAY_RENDERED`] at WARN for an envelope that could not be built.
/// The previously distributed revision stays in place. The error itself is
/// not written: only the allow-listed [`REASON_RENDER_FAILED`] code is.
pub fn overlay_render_failed() {
    tracing::warn!(
        event = OVERLAY_RENDERED,
        component = COMPONENT,
        result = "rejected",
        reason_code = REASON_RENDER_FAILED,
        "overlay render failed; retaining the distributed revision"
    );
}

/// Logs [`OVERLAY_DISTRIBUTED`]: at INFO when `applied` wrote a new revision,
/// and at DEBUG when the `ConfigMap` already held it.
pub fn overlay_distributed(overlay_revision: &str, applied: bool) {
    if applied {
        tracing::info!(
            event = OVERLAY_DISTRIBUTED,
            component = COMPONENT,
            result = "applied",
            overlay_revision,
            "overlay distributed"
        );
    } else {
        tracing::debug!(
            event = OVERLAY_DISTRIBUTED,
            component = COMPONENT,
            result = "unchanged",
            overlay_revision,
            "overlay already distributed"
        );
    }
}

#[cfg(test)]
#[expect(clippy::allow_attributes, reason = "blanket test suppressions")]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, reason = "tests")]
mod tests {
    use std::{
        collections::BTreeSet,
        io,
        sync::{Arc, Mutex},
    };

    use super::*;

    #[test]
    fn format_defaults_to_text() {
        assert_eq!(LogFormat::parse(None).unwrap(), LogFormat::Text);
        assert_eq!(LogFormat::parse(Some("")).unwrap(), LogFormat::Text);
        assert_eq!(LogFormat::parse(Some("text")).unwrap(), LogFormat::Text);
    }

    #[test]
    fn format_reads_json() {
        assert_eq!(LogFormat::parse(Some("json")).unwrap(), LogFormat::Json);
        assert_eq!(LogFormat::parse(Some(" json ")).unwrap(), LogFormat::Json);
    }

    #[test]
    fn format_rejects_unknown_values() {
        for value in ["JSON", "pretty", "ndjson", "logfmt"] {
            let error = LogFormat::parse(Some(value)).unwrap_err();
            assert!(matches!(error, LogConfigError::Format(_)), "{value}: {error}");
        }
    }

    #[test]
    fn format_displays_its_setting() {
        assert_eq!(LogFormat::Text.to_string(), "text");
        assert_eq!(LogFormat::Json.to_string(), "json");
    }

    #[test]
    fn filter_rejects_an_invalid_directive() {
        let error = LogConfig::from_values(None, Some("info,operator=verbose")).unwrap_err();
        assert!(matches!(error, LogConfigError::Filter(_)), "{error}");
    }

    #[test]
    fn filter_accepts_the_chart_forms() {
        for value in ["info", "DEBUG", "off", "info,kube=warn", "info,operator=debug"] {
            let parsed = LogConfig::from_values(None, Some(value));
            assert!(parsed.is_ok(), "{value}: {parsed:?}");
        }
    }

    #[test]
    fn unset_filter_logs_info_and_not_debug() {
        let out = logged(config(None, None), || {
            tracing::info!("kept");
            tracing::debug!("dropped");
        });
        assert!(out.contains("kept"), "{out}");
        assert!(!out.contains("dropped"), "{out}");
    }

    #[test]
    fn empty_filter_is_the_default() {
        let out = logged(config(None, Some("")), || tracing::debug!("dropped"));
        assert!(out.is_empty(), "{out}");
    }

    #[test]
    fn filter_directive_raises_one_target() {
        let out = logged(config(None, Some("warn,operator=debug")), || {
            tracing::debug!(target: "operator::controller", "operator detail");
            tracing::info!(target: "kube", "client chatter");
        });
        assert!(out.contains("operator detail"), "{out}");
        assert!(!out.contains("client chatter"), "{out}");
    }

    #[test]
    fn text_writes_one_compact_line_that_is_not_json() {
        let out = logged(config(Some("text"), None), || operator_started(Some("east-a")));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 1, "{out}");
        assert!(lines[0].contains("operator started"), "{out}");
        assert!(lines[0].contains("operator_started"), "{out}");
        assert!(serde_json::from_str::<serde_json::Value>(lines[0]).is_err(), "{out}");
    }

    #[test]
    fn json_writes_one_object_per_line() {
        let out = logged(config(Some("json"), None), || {
            tracing::info!("first");
            tracing::warn!("second");
        });
        let lines: Vec<serde_json::Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(lines.len(), 2, "{out}");
        assert_eq!(lines[0]["message"], "first");
        assert_eq!(lines[1]["level"], "WARN");
    }

    #[test]
    fn operator_started_carries_only_its_bounded_fields() {
        let out = logged(config(Some("json"), None), || operator_started(Some("east-a")));
        let line: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        let keys: BTreeSet<&str> = line.as_object().unwrap().keys().map(String::as_str).collect();
        let expected: BTreeSet<&str> = ["timestamp", "level", "target", "message", "event", "component", "site"].into();
        assert_eq!(keys, expected, "{out}");
        assert_eq!(line["event"], OPERATOR_STARTED);
        assert_eq!(line["component"], COMPONENT);
        assert_eq!(line["site"], "east-a");
        assert_eq!(line["level"], "INFO");
    }

    #[test]
    fn operator_started_without_a_site_omits_it() {
        let out = logged(config(Some("json"), None), || operator_started(None));
        let line: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert!(line.get("site").is_none(), "{out}");
        assert_eq!(line["event"], OPERATOR_STARTED);
    }

    #[test]
    fn json_never_writes_span_fields() {
        const SECRET: &str = "Bearer sk-fixture-never-logged";
        let out = logged(config(Some("json"), None), || {
            let span = tracing::info_span!("reconcile", authorization = SECRET);
            let _entered = span.enter();
            operator_started(Some("east-a"));
        });
        assert!(!out.is_empty());
        assert!(!out.contains(SECRET), "{out}");
        assert!(!out.contains("authorization"), "{out}");
        assert!(!out.contains("reconcile"), "{out}");
    }

    #[test]
    fn overlay_events_carry_only_allowed_fields() {
        let lines = json_keys("debug", || {
            overlay_rendered("ab12");
            overlay_render_failed();
            overlay_distributed("ab12", true);
            overlay_distributed("ab12", false);
        });
        assert_eq!(lines.len(), 4);
        for keys in lines {
            for key in &keys {
                assert!(ALLOWED.contains(&key.as_str()), "unexpected field {key}");
            }
        }
    }

    #[test]
    fn routine_overlay_events_stay_below_info() {
        let out = logged(config(Some("json"), None), || {
            overlay_rendered("ab12");
            overlay_distributed("ab12", false);
        });
        assert!(out.is_empty(), "{out}");
    }

    #[test]
    fn overlay_transitions_log_at_info_and_warn() {
        let out = logged(config(Some("json"), None), || {
            overlay_distributed("ab12", true);
            overlay_render_failed();
        });
        let lines: Vec<serde_json::Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(lines.len(), 2, "{out}");
        assert_eq!(lines[0]["event"], OVERLAY_DISTRIBUTED);
        assert_eq!(lines[0]["result"], "applied");
        assert_eq!(lines[0]["overlay_revision"], "ab12");
        assert_eq!(lines[0]["level"], "INFO");
        assert_eq!(lines[1]["event"], OVERLAY_RENDERED);
        assert_eq!(lines[1]["reason_code"], REASON_RENDER_FAILED);
        assert_eq!(lines[1]["level"], "WARN");
    }

    // Test Utilities

    /// Collects everything a subscriber writes.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'writer> MakeWriter<'writer> for Capture {
        type Writer = Self;

        fn make_writer(&'writer self) -> Self::Writer {
            self.clone()
        }
    }

    /// One capture at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    /// A dispatcher kept alive for the whole test run. A callsite first reached by a
    /// test with no subscriber would otherwise cache "never" and stay silent in a
    /// capture running beside it; with one dispatcher always live it cannot.
    static KEEPALIVE: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();

    /// Runs `body` under `config`, returning what it logged.
    fn logged(config: LogConfig, body: impl FnOnce()) -> String {
        let _serial = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        KEEPALIVE.get_or_init(|| tracing::Dispatch::new(tracing_subscriber::registry()));
        let capture = Capture::default();
        let subscriber = config.subscriber(capture.clone());
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            body();
        });
        capture.text()
    }

    fn config(format: Option<&str>, filter: Option<&str>) -> LogConfig {
        LogConfig::from_values(format, filter).expect("valid log configuration")
    }

    /// The keys of every JSON line `body` logs under `filter`.
    fn json_keys(filter: &str, body: impl FnOnce()) -> Vec<BTreeSet<String>> {
        let out = logged(config(Some("json"), Some(filter)), body);
        out.lines()
            .map(|line| {
                let value: serde_json::Value = serde_json::from_str(line).unwrap();
                value.as_object().unwrap().keys().cloned().collect()
            })
            .collect()
    }

    /// Fields every routing-state event line may carry, beside the formatter's own.
    const ALLOWED: [&str; 12] = [
        "timestamp",
        "level",
        "target",
        "message",
        "event",
        "component",
        "result",
        "reason_code",
        "site",
        "overlay_revision",
        "retained_revision",
        "overlay_age_seconds",
    ];
}

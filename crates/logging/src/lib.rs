// SPDX-License-Identifier: Apache-2.0

//! Shared structured log configuration for Grid binaries.
//!
//! `RUST_LOG` filters what is written, defaulting to `info`, and
//! `GRID_LOG_FORMAT` picks `text` or `json`. Both are parsed strictly: a value
//! the binary cannot read stops startup instead of being dropped silently.
//!
//! JSON lines flatten each event's own fields and never write span fields, so a
//! value recorded on a span cannot reach a log line by way of an unrelated event.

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

/// How log lines are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// One compact, human-readable line per event.
    Text,
    /// One JSON object per line, for a log collector.
    Json,
}

impl LogFormat {
    /// Parses a `GRID_LOG_FORMAT` value.  An empty or absent value returns
    /// `default_format` so each binary can choose its own built-in default.
    ///
    /// # Errors
    ///
    /// [`LogConfigError::Format`] for anything other than `text` or `json`.
    pub fn parse(value: Option<&str>, default_format: Self) -> Result<Self, LogConfigError> {
        match value.map(str::trim).unwrap_or_default() {
            "" => Ok(default_format),
            "text" => Ok(Self::Text),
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

/// A log setting a Grid binary could not read.
#[derive(Debug, thiserror::Error)]
pub enum LogConfigError {
    /// `GRID_LOG_FORMAT` named an unknown format.
    #[error("{FORMAT_ENV} must be text or json, not {0:?}")]
    Format(String),
    /// `RUST_LOG` held a directive that does not parse.
    #[error("{FILTER_ENV} is not a valid filter: {0}")]
    Filter(#[from] ParseError),
    /// A variable was set but is not UTF-8.
    #[error("{0} is not valid UTF-8")]
    NotUnicode(&'static str),
    /// A subscriber was already installed.
    #[error("cannot install the log subscriber: {0}")]
    Init(TryInitError),
}

/// Log format and filter, read once at startup.
#[derive(Debug)]
pub struct LogConfig {
    /// How lines are written.
    format: LogFormat,
    /// Which events are written.
    filter: EnvFilter,
}

impl LogConfig {
    /// Build a configuration from raw environment values.
    ///
    /// An empty or absent `format` applies `default_format`; an empty or absent
    /// `filter` defaults to `info`. No directive is silently dropped.
    ///
    /// # Errors
    ///
    /// [`LogConfigError`] when either value does not parse.
    pub fn from_values(
        format: Option<&str>,
        filter: Option<&str>,
        default_format: LogFormat,
    ) -> Result<Self, LogConfigError> {
        let format = LogFormat::parse(format, default_format)?;
        let filter = EnvFilter::builder()
            .with_default_directive(LevelFilter::INFO.into())
            .parse(filter.map(str::trim).unwrap_or_default())?;
        Ok(Self { format, filter })
    }

    /// Read [`FORMAT_ENV`] and [`FILTER_ENV`] from the environment.
    ///
    /// An unset `GRID_LOG_FORMAT` applies `default_format`.
    ///
    /// # Errors
    ///
    /// [`LogConfigError`] when either variable is set to an unrecognised value.
    pub fn from_env(default_format: LogFormat) -> Result<Self, LogConfigError> {
        let format = read_env(FORMAT_ENV)?;
        let filter = read_env(FILTER_ENV)?;
        Self::from_values(format.as_deref(), filter.as_deref(), default_format)
    }

    /// The resolved log format.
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

    /// Install this configuration as the process-wide subscriber writing to stdout.
    ///
    /// # Errors
    ///
    /// [`LogConfigError::Init`] when a subscriber is already installed.
    pub fn init(self) -> Result<(), LogConfigError> {
        self.subscriber(std::io::stdout)
            .try_init()
            .map_err(LogConfigError::Init)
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

// ---------------------------------------------------------------------------
// Test capture
// ---------------------------------------------------------------------------

/// Collects subscriber output for tests.
///
/// Exposed to downstream crates' test suites via the `test-capture` feature.
#[cfg(any(test, feature = "test-capture"))]
pub mod capture {
    use std::{
        io,
        sync::{Arc, Mutex},
    };

    use tracing_subscriber::fmt::MakeWriter;

    use super::{LogConfig, LogFormat};

    /// Everything a subscriber wrote.
    #[derive(Clone, Default)]
    pub struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        /// The captured output as text.
        pub fn text(&self) -> String {
            self.0
                .lock()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default()
        }
    }

    impl io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if let Ok(mut bytes) = self.0.lock() {
                bytes.extend_from_slice(buf);
            }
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
    pub static SERIAL: Mutex<()> = Mutex::new(());

    /// A dispatcher kept alive for the whole test run so callsites reached by a
    /// test with no subscriber do not cache "never" and stay silent in later captures.
    pub static KEEPALIVE: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();

    /// Run `body` with JSON logs at `filter`, returning what it logged.
    pub fn json_logs<F: FnOnce()>(filter: &str, body: F) -> String {
        let _serial = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        KEEPALIVE.get_or_init(|| tracing::Dispatch::new(tracing_subscriber::registry()));
        let capture = Capture::default();
        let Ok(config) = LogConfig::from_values(Some("json"), Some(filter), LogFormat::Json) else {
            return String::new();
        };
        tracing::subscriber::with_default(config.subscriber(capture.clone()), || {
            tracing::callsite::rebuild_interest_cache();
            body();
        });
        capture.text()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[expect(clippy::allow_attributes, reason = "blanket test suppressions")]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn format_defaults_to_the_caller_supplied_default() {
        assert_eq!(LogFormat::parse(None, LogFormat::Json).unwrap(), LogFormat::Json);
        assert_eq!(LogFormat::parse(Some(""), LogFormat::Text).unwrap(), LogFormat::Text);
        assert_eq!(
            LogFormat::parse(Some("json"), LogFormat::Text).unwrap(),
            LogFormat::Json
        );
        assert_eq!(
            LogFormat::parse(Some("text"), LogFormat::Json).unwrap(),
            LogFormat::Text
        );
    }

    #[test]
    fn format_rejects_unknown_values() {
        for value in ["JSON", "pretty", "ndjson"] {
            assert!(
                matches!(
                    LogFormat::parse(Some(value), LogFormat::Text),
                    Err(LogConfigError::Format(_))
                ),
                "{value}"
            );
        }
    }

    #[test]
    fn filter_rejects_invalid_directives() {
        assert!(matches!(
            LogConfig::from_values(None, Some("info,target=loud"), LogFormat::Json),
            Err(LogConfigError::Filter(_))
        ));
    }

    #[test]
    fn json_output_is_one_object_per_line() {
        let out = capture::json_logs("info", || {
            tracing::info!("first");
            tracing::warn!("second");
        });
        let lines: Vec<serde_json::Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["message"], "first");
        assert_eq!(lines[1]["level"], "WARN");
    }

    #[test]
    fn debug_is_suppressed_at_the_info_default() {
        let out = capture::json_logs("info", || {
            tracing::info!("kept");
            tracing::debug!("dropped");
        });
        let line: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(line["message"], "kept");
    }
}

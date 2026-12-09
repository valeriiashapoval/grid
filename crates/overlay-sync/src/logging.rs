// SPDX-License-Identifier: Apache-2.0

//! Sidecar log output: JSON lines by default, or compact text.
//!
//! `RUST_LOG` filters what is written, defaulting to `info`, and
//! `GRID_LOG_FORMAT` picks `json` (this sidecar's default) or `text`. Both are
//! parsed strictly, so a directive the sidecar cannot read stops it at startup
//! instead of being dropped. JSON lines flatten each event's own fields and
//! never write span fields.

use std::{env, fmt};

use tracing::Subscriber;
use tracing_subscriber::{
    EnvFilter,
    filter::{LevelFilter, ParseError},
    fmt::MakeWriter,
    util::{SubscriberInitExt as _, TryInitError},
};

/// Environment variable naming the log format.
const FORMAT_ENV: &str = "GRID_LOG_FORMAT";

/// Environment variable holding the log filter directives.
const FILTER_ENV: &str = "RUST_LOG";

/// A log setting the sidecar could not read.
#[derive(Debug)]
pub(crate) enum LogConfigError {
    /// `GRID_LOG_FORMAT` named no known format.
    Format(String),
    /// `RUST_LOG` held a directive that does not parse.
    Filter(ParseError),
    /// A variable was set but is not UTF-8.
    NotUnicode(&'static str),
    /// A subscriber was already installed.
    Init(TryInitError),
}

impl fmt::Display for LogConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(value) => write!(f, "{FORMAT_ENV} must be text or json, not {value:?}"),
            Self::Filter(error) => write!(f, "{FILTER_ENV} is not a valid filter: {error}"),
            Self::NotUnicode(name) => write!(f, "{name} is not valid UTF-8"),
            Self::Init(error) => write!(f, "cannot install the log subscriber: {error}"),
        }
    }
}

/// The sidecar's log format and filter.
#[derive(Debug)]
pub(crate) struct LogConfig {
    /// One JSON object per line when true, else compact text.
    json: bool,
    /// Which events are written.
    filter: EnvFilter,
}

impl LogConfig {
    /// Builds a configuration from a format and a filter value. Unset or empty
    /// values mean `json` and `info`.
    pub(crate) fn from_values(format: Option<&str>, filter: Option<&str>) -> Result<Self, LogConfigError> {
        let json = match format.map(str::trim).unwrap_or_default() {
            "" | "json" => true,
            "text" => false,
            other => return Err(LogConfigError::Format(other.to_owned())),
        };
        let filter = EnvFilter::builder()
            .with_default_directive(LevelFilter::INFO.into())
            .parse(filter.map(str::trim).unwrap_or_default())
            .map_err(LogConfigError::Filter)?;
        Ok(Self { json, filter })
    }

    /// Reads `GRID_LOG_FORMAT` and `RUST_LOG` from the environment.
    pub(crate) fn from_env() -> Result<Self, LogConfigError> {
        let format = read_env(FORMAT_ENV)?;
        let filter = read_env(FILTER_ENV)?;
        Self::from_values(format.as_deref(), filter.as_deref())
    }

    /// A subscriber writing to `writer` in this configuration.
    pub(crate) fn subscriber<W>(self, writer: W) -> Box<dyn Subscriber + Send + Sync>
    where
        W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
    {
        let builder = tracing_subscriber::fmt()
            .with_writer(writer)
            .with_env_filter(self.filter);
        if self.json {
            Box::new(
                builder
                    .json()
                    .with_ansi(false)
                    .flatten_event(true)
                    .with_current_span(false)
                    .with_span_list(false)
                    .finish(),
            )
        } else {
            Box::new(builder.compact().finish())
        }
    }

    /// Installs this configuration as the process-wide subscriber on stdout.
    pub(crate) fn init(self) -> Result<(), LogConfigError> {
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

#[cfg(test)]
pub(crate) mod capture {
    //! Collects what a subscriber writes, for tests.

    use std::{
        io,
        sync::{Arc, Mutex},
    };

    use tracing_subscriber::fmt::MakeWriter;

    use super::LogConfig;

    /// Everything a subscriber wrote.
    #[derive(Clone, Default)]
    pub(crate) struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        /// The captured output as text.
        fn text(&self) -> String {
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
    static SERIAL: Mutex<()> = Mutex::new(());

    /// A dispatcher kept alive for the whole test run. A callsite first reached by a
    /// test with no subscriber would otherwise cache "never" and stay silent in a
    /// capture running beside it; with one dispatcher always live it cannot.
    static KEEPALIVE: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();

    /// Runs `body` with JSON logs at `filter`, returning what it logged.
    pub(crate) fn json_logs(filter: &str, body: impl FnOnce()) -> String {
        let _serial = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        KEEPALIVE.get_or_init(|| tracing::Dispatch::new(tracing_subscriber::registry()));
        let capture = Capture::default();
        let Ok(config) = LogConfig::from_values(Some("json"), Some(filter)) else {
            return String::new();
        };
        tracing::subscriber::with_default(config.subscriber(capture.clone()), || {
            tracing::callsite::rebuild_interest_cache();
            body();
        });
        capture.text()
    }
}

#[cfg(test)]
#[expect(clippy::allow_attributes, reason = "blanket test suppressions")]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_json_at_info() {
        let config = LogConfig::from_values(None, None).unwrap();
        assert!(config.json);
        let out = capture::json_logs("", || {
            tracing::info!("kept");
            tracing::debug!("dropped");
        });
        let line: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(line["message"], "kept");
    }

    #[test]
    fn reads_text() {
        assert!(!LogConfig::from_values(Some("text"), None).unwrap().json);
    }

    #[test]
    fn rejects_unknown_format_and_bad_filter() {
        assert!(matches!(
            LogConfig::from_values(Some("pretty"), None),
            Err(LogConfigError::Format(_))
        ));
        assert!(matches!(
            LogConfig::from_values(None, Some("info,overlay_sync=loud")),
            Err(LogConfigError::Filter(_))
        ));
    }
}

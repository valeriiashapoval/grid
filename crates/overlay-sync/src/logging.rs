// SPDX-License-Identifier: Apache-2.0

//! Sidecar log output: JSON lines by default, or compact text.
//!
//! `RUST_LOG` filters what is written, defaulting to `info`, and
//! `GRID_LOG_FORMAT` picks `json` (this sidecar's default) or `text`. Both are
//! parsed strictly, so a directive the sidecar cannot read stops it at startup
//! instead of being dropped. See [`grid_logging`] for the shared implementation.

pub(crate) use grid_logging::{LogConfig, LogConfigError, LogFormat};

/// Read the sidecar's log configuration from the environment.
///
/// An unset `GRID_LOG_FORMAT` defaults to `json` for structured collector output.
pub(crate) fn from_env() -> Result<LogConfig, LogConfigError> {
    LogConfig::from_env(LogFormat::Json)
}

#[cfg(test)]
pub(crate) use grid_logging::capture;

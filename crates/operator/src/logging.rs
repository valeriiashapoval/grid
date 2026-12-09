// SPDX-License-Identifier: Apache-2.0

//! Operator log output: compact text or newline-delimited JSON on stdout.
//!
//! `RUST_LOG` filters what is written, defaulting to `info`, and
//! `GRID_LOG_FORMAT` picks `text` (the operator's default) or `json`. Both are
//! parsed strictly: a value the operator cannot read stops startup rather than
//! dropping directives and logging something other than what was asked for.
//! See [`grid_logging`] for the shared implementation.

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
    use std::collections::BTreeSet;

    use grid_logging::{LogConfig, LogConfigError, LogFormat, capture};

    use super::*;

    #[test]
    fn format_defaults_to_text() {
        assert_eq!(LogFormat::parse(None, LogFormat::Text).unwrap(), LogFormat::Text);
        assert_eq!(LogFormat::parse(Some(""), LogFormat::Text).unwrap(), LogFormat::Text);
        assert_eq!(
            LogFormat::parse(Some("text"), LogFormat::Text).unwrap(),
            LogFormat::Text
        );
    }

    #[test]
    fn format_reads_json() {
        assert_eq!(
            LogFormat::parse(Some("json"), LogFormat::Text).unwrap(),
            LogFormat::Json
        );
        assert_eq!(
            LogFormat::parse(Some(" json "), LogFormat::Text).unwrap(),
            LogFormat::Json
        );
    }

    #[test]
    fn format_rejects_unknown_values() {
        for value in ["JSON", "pretty", "ndjson", "logfmt"] {
            let error = LogFormat::parse(Some(value), LogFormat::Text).unwrap_err();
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
        let error = LogConfig::from_values(None, Some("info,operator=verbose"), LogFormat::Text).unwrap_err();
        assert!(matches!(error, LogConfigError::Filter(_)), "{error}");
    }

    #[test]
    fn filter_accepts_the_chart_forms() {
        for value in ["info", "DEBUG", "off", "info,kube=warn", "info,operator=debug"] {
            let parsed = LogConfig::from_values(None, Some(value), LogFormat::Text);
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

    /// Runs `body` under `config`, returning what it logged.
    fn logged(config: LogConfig, body: impl FnOnce()) -> String {
        let _serial = capture::SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        capture::KEEPALIVE.get_or_init(|| tracing::Dispatch::new(tracing_subscriber::registry()));
        let cap = capture::Capture::default();
        tracing::subscriber::with_default(config.subscriber(cap.clone()), || {
            tracing::callsite::rebuild_interest_cache();
            body();
        });
        cap.text()
    }

    fn config(format: Option<&str>, filter: Option<&str>) -> LogConfig {
        LogConfig::from_values(format, filter, LogFormat::Text).expect("valid log configuration")
    }

    /// The keys of every JSON line `body` logs under `filter`.
    fn json_keys(filter: &str, body: impl FnOnce()) -> Vec<BTreeSet<String>> {
        let out = capture::json_logs(filter, body);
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

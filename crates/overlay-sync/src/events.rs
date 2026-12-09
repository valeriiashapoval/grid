// SPDX-License-Identifier: Apache-2.0

//! Routing-state events the sidecar logs at its reload boundary.
//!
//! Each event carries only bounded fields: `event`, `component`, `result`,
//! `reason_code`, `site`, `overlay_revision`, `retained_revision`, and
//! `overlay_age_seconds`. A `reason_code` is always one of [`ReasonCode`]'s
//! values. Rejected payloads, validation detail, Kubernetes objects, and
//! error text are never written, so nothing an update carries can reach a
//! log line by way of its rejection.

use crate::validation::RejectionReason;

/// The `component` field on every sidecar event.
pub(crate) const COMPONENT: &str = "overlay_sync";

/// A valid overlay was published, or a valid last-known-good file restored.
pub(crate) const RELOAD_ACCEPTED: &str = "overlay_reload_accepted";

/// An update was refused and the served revision kept.
pub(crate) const RELOAD_REJECTED: &str = "overlay_reload_rejected";

/// The served overlay passed, or came back under, its stale threshold.
pub(crate) const STALE: &str = "overlay_stale";

/// The allow-listed classification of a refused update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReasonCode {
    /// The envelope failed validation.
    Validation(RejectionReason),
    /// The `ConfigMap` holds no overlay under the configured key.
    MissingKey,
    /// The overlay was valid but could not be written to the shared volume.
    WriteFailed,
}

impl ReasonCode {
    /// The bounded string logged as `reason_code`.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Validation(reason) => reason.as_str(),
            Self::MissingKey => "missing_key",
            Self::WriteFailed => "write_failed",
        }
    }
}

/// How an accepted overlay came to be served.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Accepted {
    /// Validated from the source and written to the shared volume.
    Written,
    /// Read back from the shared volume when the sidecar restarted.
    Restored,
}

impl Accepted {
    /// The bounded string logged as `result`.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Written => "written",
            Self::Restored => "restored",
        }
    }
}

/// Logs [`RELOAD_ACCEPTED`] at INFO: the serving revision is now `overlay_revision`.
pub(crate) fn reload_accepted(site: &str, overlay_revision: &str, how: Accepted) {
    tracing::info!(
        event = RELOAD_ACCEPTED,
        component = COMPONENT,
        result = how.as_str(),
        site,
        overlay_revision,
        "overlay reload accepted"
    );
}

/// Logs [`RELOAD_REJECTED`] at WARN, naming the revision still served, if any.
pub(crate) fn reload_rejected(site: &str, reason: ReasonCode, retained_revision: Option<&str>) {
    tracing::warn!(
        event = RELOAD_REJECTED,
        component = COMPONENT,
        result = "rejected",
        reason_code = reason.as_str(),
        site,
        retained_revision,
        "overlay reload rejected; retaining the served revision"
    );
}

/// Logs [`STALE`] at WARN when the served overlay crosses its stale threshold.
pub(crate) fn became_stale(site: &str, overlay_revision: Option<&str>, overlay_age_seconds: u64) {
    tracing::warn!(
        event = STALE,
        component = COMPONENT,
        result = "stale",
        site,
        overlay_revision,
        overlay_age_seconds,
        "served overlay is stale; reporting not ready"
    );
}

/// Logs [`STALE`] at INFO when a stale overlay is current again.
pub(crate) fn stale_recovered(site: &str, overlay_revision: Option<&str>) {
    tracing::info!(
        event = STALE,
        component = COMPONENT,
        result = "recovered",
        site,
        overlay_revision,
        "served overlay is current again"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_codes_are_the_allow_list() {
        let codes = [
            ReasonCode::Validation(RejectionReason::Malformed),
            ReasonCode::Validation(RejectionReason::UnsupportedSchema),
            ReasonCode::Validation(RejectionReason::ScopeMismatch),
            ReasonCode::Validation(RejectionReason::DigestMismatch),
            ReasonCode::Validation(RejectionReason::RevisionDigestMismatch),
            ReasonCode::Validation(RejectionReason::Oversized),
            ReasonCode::MissingKey,
            ReasonCode::WriteFailed,
        ]
        .map(ReasonCode::as_str);
        assert_eq!(
            codes,
            [
                "malformed",
                "unsupported_schema",
                "scope_mismatch",
                "digest_mismatch",
                "revision_digest_mismatch",
                "oversized",
                "missing_key",
                "write_failed",
            ]
        );
    }
}

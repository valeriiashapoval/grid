// SPDX-License-Identifier: Apache-2.0

//! Sidecar status tracking.
//!
//! Thread-safe status that tracks the current overlay revision, write
//! timestamps, and degraded state.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use serde::Serialize;

// ---------------------------------------------------------------------------
// Sidecar state
// ---------------------------------------------------------------------------

/// Observable sidecar state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SidecarState {
    /// No valid overlay has been written yet.
    Cold,
    /// A valid overlay is being served.
    Ready,
    /// A valid overlay was served, but the source is degraded.
    ReadyDegraded,
}

impl std::fmt::Display for SidecarState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cold => f.write_str("cold"),
            Self::Ready => f.write_str("ready"),
            Self::ReadyDegraded => f.write_str("ready_degraded"),
        }
    }
}

// ---------------------------------------------------------------------------
// Status response
// ---------------------------------------------------------------------------

/// JSON response for the `/status` endpoint.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct StatusResponse {
    /// Watched namespace.
    namespace: String,
    /// Watched `ConfigMap` name.
    config_map: String,
    /// `ConfigMap` data key.
    data_key: String,
    /// Last observed overlay revision (hex), if any.
    observed_overlay_revision: Option<String>,
    /// Last successfully written overlay revision (hex), if any.
    written_overlay_revision: Option<String>,
    /// Timestamp of last observation (RFC 3339), if any.
    last_observed_at: Option<String>,
    /// Timestamp of last write (RFC 3339), if any.
    last_written_at: Option<String>,
    /// Current sidecar state.
    state: String,
    /// Reason for degraded state, if any.
    degraded_reason: Option<String>,
    /// Bounded code of the latest update refused while the served revision was kept, if any.
    last_rejection_reason: Option<&'static str>,
    /// Whether the served overlay has been degraded past its stale threshold.
    stale: bool,
    /// Seconds since the served overlay was written, if one is served.
    overlay_age_seconds: Option<u64>,
}

/// A served overlay that has been unable to refresh for longer than its threshold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StaleSnapshot {
    /// The revision still served.
    pub(crate) revision: Option<String>,
    /// How long ago that revision was written.
    pub(crate) age: Duration,
}

// ---------------------------------------------------------------------------
// Shared status
// ---------------------------------------------------------------------------

/// Mutable inner state behind the lock.
#[derive(Debug)]
struct StatusInner {
    /// Current sidecar state.
    state: SidecarState,
    /// Last observed overlay revision.
    observed_revision: Option<String>,
    /// Last written overlay revision.
    written_revision: Option<String>,
    /// Last observation time.
    last_observed_at: Option<SystemTime>,
    /// Last write time.
    last_written_at: Option<SystemTime>,
    /// Degraded reason.
    degraded_reason: Option<String>,
    /// When the current degraded spell began.
    degraded_since: Option<SystemTime>,
    /// Bounded code of the latest refused update, cleared once the source is valid again.
    last_rejection: Option<&'static str>,
}

/// Thread-safe sidecar status.
#[derive(Clone, Debug)]
pub(crate) struct SharedStatus {
    /// Configuration values for the status response.
    namespace: String,
    /// Watched `ConfigMap` name.
    config_map: String,
    /// `ConfigMap` data key.
    data_key: String,
    /// Mutable state.
    inner: Arc<Mutex<StatusInner>>,
}

impl SharedStatus {
    /// Create a new status tracker in the `Cold` state.
    pub(crate) fn new(namespace: &str, config_map: &str, data_key: &str) -> Self {
        Self {
            namespace: namespace.to_owned(),
            config_map: config_map.to_owned(),
            data_key: data_key.to_owned(),
            inner: Arc::new(Mutex::new(StatusInner {
                state: SidecarState::Cold,
                observed_revision: None,
                written_revision: None,
                last_observed_at: None,
                last_written_at: None,
                degraded_reason: None,
                degraded_since: None,
                last_rejection: None,
            })),
        }
    }

    /// Record an observed revision.
    pub(crate) fn record_observed(&self, revision: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.observed_revision = Some(revision.to_owned());
            inner.last_observed_at = Some(SystemTime::now());
        }
    }

    /// Record a successful write and transition to Ready.
    pub(crate) fn record_written(&self, revision: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.written_revision = Some(revision.to_owned());
            inner.last_written_at = Some(SystemTime::now());
            inner.state = SidecarState::Ready;
            inner.degraded_reason = None;
            inner.degraded_since = None;
            inner.last_rejection = None;
        }
    }

    /// Mark the sidecar as degraded with a reason.
    pub(crate) fn mark_degraded(&self, reason: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.state != SidecarState::Cold {
                inner.state = SidecarState::ReadyDegraded;
            }
            inner.degraded_reason = Some(reason.to_owned());
            inner.degraded_since.get_or_insert_with(SystemTime::now);
        }
    }

    /// Record a refused update: the served revision stays, and the sidecar is degraded.
    pub(crate) fn record_rejected(&self, reason: &'static str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.last_rejection = Some(reason);
        }
        self.mark_degraded(reason);
    }

    /// Clear degraded state (back to Ready if not Cold).
    pub(crate) fn clear_degraded(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.state == SidecarState::ReadyDegraded {
                inner.state = SidecarState::Ready;
            }
            inner.degraded_reason = None;
            inner.degraded_since = None;
            inner.last_rejection = None;
        }
    }

    /// The served overlay, when it has been degraded for at least `stale_after`.
    ///
    /// A cold sidecar serves nothing and is never stale; it is already not ready.
    /// No threshold means staleness is not tracked.
    pub(crate) fn stale(&self, now: SystemTime, stale_after: Option<Duration>) -> Option<StaleSnapshot> {
        let threshold = stale_after?;
        let (state, degraded_since, revision, written_at) = {
            let inner = self.inner.lock().ok()?;
            (
                inner.state,
                inner.degraded_since,
                inner.written_revision.clone(),
                inner.last_written_at,
            )
        };
        if state != SidecarState::ReadyDegraded {
            return None;
        }
        let degraded_for = now.duration_since(degraded_since?).unwrap_or_default();
        (degraded_for >= threshold).then(|| StaleSnapshot {
            revision,
            age: written_at
                .and_then(|written| now.duration_since(written).ok())
                .unwrap_or_default(),
        })
    }

    /// How long ago the served overlay was written, if one is served.
    pub(crate) fn overlay_age(&self, now: SystemTime) -> Option<Duration> {
        let written = self.inner.lock().ok()?.last_written_at?;
        Some(now.duration_since(written).unwrap_or_default())
    }

    /// Whether the sidecar should report ready at `now`: a valid overlay is served
    /// and it is not stale.
    pub(crate) fn is_ready_at(&self, now: SystemTime, stale_after: Option<Duration>) -> bool {
        self.is_ready() && self.stale(now, stale_after).is_none()
    }

    /// Whether the sidecar is ready (has written at least one valid overlay).
    pub(crate) fn is_ready(&self) -> bool {
        self.inner.lock().is_ok_and(|inner| inner.state != SidecarState::Cold)
    }

    /// Get the current written revision, if any.
    pub(crate) fn written_revision(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|inner| inner.written_revision.clone())
    }

    /// Build the JSON status response, with no stale threshold.
    #[cfg(test)]
    pub(crate) fn to_response(&self) -> StatusResponse {
        self.to_response_at(SystemTime::now(), None)
    }

    /// Build the JSON status response as of `now`.
    pub(crate) fn to_response_at(&self, now: SystemTime, stale_after: Option<Duration>) -> StatusResponse {
        let is_stale = self.stale(now, stale_after).is_some();
        let overlay_age_seconds = self.overlay_age(now).map(|age| age.as_secs());
        let (state, observed_rev, written_rev, obs_at, write_at, degraded, rejection) = match self.inner.lock() {
            Ok(inner) => (
                inner.state.to_string(),
                inner.observed_revision.clone(),
                inner.written_revision.clone(),
                inner.last_observed_at.map(format_rfc3339),
                inner.last_written_at.map(format_rfc3339),
                inner.degraded_reason.clone(),
                inner.last_rejection,
            ),
            Err(_) => ("unknown".to_owned(), None, None, None, None, None, None),
        };
        StatusResponse {
            namespace: self.namespace.clone(),
            config_map: self.config_map.clone(),
            data_key: self.data_key.clone(),
            observed_overlay_revision: observed_rev,
            written_overlay_revision: written_rev,
            last_observed_at: obs_at,
            last_written_at: write_at,
            state,
            degraded_reason: degraded,
            last_rejection_reason: rejection,
            stale: is_stale,
            overlay_age_seconds,
        }
    }
}

#[cfg(test)]
impl StatusResponse {
    /// The bounded rejection code set while an update could not be installed, if any.
    pub(crate) fn last_rejection_reason(&self) -> Option<&'static str> {
        self.last_rejection_reason
    }

    /// Whether the served overlay has been degraded past its stale threshold.
    pub(crate) fn is_stale(&self) -> bool {
        self.stale
    }
}

/// Format a `SystemTime` as a simplified RFC 3339 string.
fn format_rfc3339(t: SystemTime) -> String {
    let dur = t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs();
    let (days, rem) = (total_secs / 86400, total_secs % 86400);
    let (hours, rem) = (rem / 3600, rem % 3600);
    let (mins, secs) = (rem / 60, rem % 60);

    let (y, m, d) = days_to_date(days);
    format!("{y:04}-{m:02}-{d:02}T{hours:02}:{mins:02}:{secs:02}Z")
}

/// Convert days since Unix epoch to (year, month, day).
fn days_to_date(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[expect(clippy::allow_attributes, reason = "blanket test suppressions")]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn initial_state_is_cold() {
        let s = SharedStatus::new("ns", "cm", "key");
        assert!(!s.is_ready());
        let r = s.to_response();
        assert_eq!(r.state, "cold");
    }

    #[test]
    fn becomes_ready_after_write() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_observed("abc123");
        s.record_written("abc123");
        assert!(s.is_ready());
        let r = s.to_response();
        assert_eq!(r.state, "ready");
        assert_eq!(r.written_overlay_revision.as_deref(), Some("abc123"));
    }

    #[test]
    fn degraded_after_source_issue() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        s.mark_degraded("configmap_deleted");
        let r = s.to_response();
        assert_eq!(r.state, "ready_degraded");
        assert_eq!(r.degraded_reason.as_deref(), Some("configmap_deleted"));
    }

    #[test]
    fn clear_degraded_returns_to_ready() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        s.mark_degraded("api_unavailable");
        s.clear_degraded();
        let r = s.to_response();
        assert_eq!(r.state, "ready");
        assert!(r.degraded_reason.is_none());
    }

    #[test]
    fn cold_stays_cold_when_degraded() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.mark_degraded("api_unavailable");
        assert!(!s.is_ready());
        let r = s.to_response();
        assert_eq!(r.state, "cold");
    }

    #[test]
    fn rejection_keeps_the_served_revision_and_reports_it() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        s.record_rejected("malformed");
        assert!(s.is_ready(), "the last-known-good overlay is still served");
        assert_eq!(s.written_revision().as_deref(), Some("abc123"));
        let r = s.to_response();
        assert_eq!(r.state, "ready_degraded");
        assert_eq!(r.last_rejection_reason(), Some("malformed"));
    }

    #[test]
    fn a_valid_write_clears_the_rejection() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        s.record_rejected("scope_mismatch");
        s.record_written("def456");
        let r = s.to_response();
        assert_eq!(r.state, "ready");
        assert!(r.last_rejection_reason().is_none());
    }

    #[test]
    fn stale_after_the_threshold_only() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        s.mark_degraded("api_unavailable");
        let now = SystemTime::now();
        let threshold = Some(Duration::from_secs(60));
        assert!(s.stale(now, threshold).is_none());
        assert!(s.is_ready_at(now, threshold));
        let later = now + Duration::from_secs(61);
        let stale = s.stale(later, threshold).expect("stale past the threshold");
        assert_eq!(stale.revision.as_deref(), Some("abc123"));
        assert!(stale.age >= Duration::from_secs(61));
        assert!(!s.is_ready_at(later, threshold));
        assert!(s.to_response_at(later, threshold).is_stale());
    }

    #[test]
    fn no_threshold_is_never_stale() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        s.mark_degraded("deleted");
        let much_later = SystemTime::now() + Duration::from_secs(86_400);
        assert!(s.stale(much_later, None).is_none());
        assert!(s.is_ready_at(much_later, None));
    }

    #[test]
    fn healthy_is_never_stale_however_old() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        let much_later = SystemTime::now() + Duration::from_secs(86_400);
        assert!(s.stale(much_later, Some(Duration::from_secs(60))).is_none());
    }

    #[test]
    fn cold_start_stays_not_ready_and_is_never_stale() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_rejected("malformed");
        let later = SystemTime::now() + Duration::from_secs(600);
        assert!(s.stale(later, Some(Duration::from_secs(1))).is_none());
        assert!(!s.is_ready_at(later, Some(Duration::from_secs(1))));
        assert_eq!(s.to_response().state, "cold");
    }

    #[test]
    fn recovery_clears_staleness() {
        let s = SharedStatus::new("ns", "cm", "key");
        s.record_written("abc123");
        s.mark_degraded("api_unavailable");
        s.clear_degraded();
        let later = SystemTime::now() + Duration::from_secs(600);
        assert!(s.stale(later, Some(Duration::from_secs(60))).is_none());
    }
}

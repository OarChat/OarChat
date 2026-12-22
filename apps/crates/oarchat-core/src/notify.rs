use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelNotifyLevel {
    #[default]
    All,
    Mentions,
    Nothing,
}

/// Resolves the effective notification level for a channel, matching Flutter's
/// `NotificationPolicy.effectiveLevel` and `backend/src/push.rs`:
/// - Explicit per-channel overrides (`all`, `mentions`, `none`/`mute`/`muted`/`nothing`) win.
/// - `inherit` on a DM behaves as `All` (so private conversations notify unless muted).
/// - `inherit` on a channel falls back to global `mentions_only`.
pub fn effective_channel_notify_level(
    override_level: Option<&str>,
    is_direct: bool,
    mentions_only: bool,
) -> ChannelNotifyLevel {
    match override_level.map(str::trim) {
        Some("all") => ChannelNotifyLevel::All,
        Some("mentions") => ChannelNotifyLevel::Mentions,
        Some("none" | "mute" | "muted" | "nothing") => ChannelNotifyLevel::Nothing,
        _ if is_direct => ChannelNotifyLevel::All,
        _ if mentions_only => ChannelNotifyLevel::Mentions,
        _ => ChannelNotifyLevel::All,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FocusModeState {
    pub active: bool,
    pub until: Option<DateTime<Utc>>,
}

impl FocusModeState {
    pub fn is_silencing(&self, now: DateTime<Utc>) -> bool {
        self.active && self.until.is_none_or(|d| now < d)
    }

    /// Next local calendar day at 09:00 (`DateTime(y, m, d + 1, 9, 0)`), matching Flutter's
    /// `focusUntilTomorrow(now)`.
    pub fn until_tomorrow_local(now_utc: DateTime<Utc>) -> DateTime<Utc> {
        let local_now = now_utc.with_timezone(&Local);
        let tomorrow = local_now.date_naive() + Duration::days(1);
        let nine_am = NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN);
        let naive = tomorrow.and_time(nine_am);
        Local
            .from_local_datetime(&naive)
            .earliest()
            .or_else(|| Local.from_local_datetime(&naive).latest())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|| now_utc + Duration::hours(12))
    }

    /// Formats a focus expiry timestamp as local `HH:MM`.
    pub fn format_until_hm(until: DateTime<Utc>) -> String {
        let local = until.with_timezone(&Local);
        format!("{:02}:{:02}", local.hour(), local.minute())
    }
}

fn default_quiet_days() -> Vec<u8> {
    vec![1, 2, 3, 4, 5]
}

fn default_legacy_quiet_days() -> Vec<u8> {
    vec![1, 2, 3, 4, 5, 6, 7]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHours {
    pub enabled: bool,
    /// ISO weekday numbers (`1` = Monday … `7` = Sunday), sorted & deduplicated.
    /// Legacy persisted configs that predate `days` default to all 7 days (matching backend `push.rs`).
    #[serde(default = "default_legacy_quiet_days")]
    pub days: Vec<u8>,
    pub start_minute: u16,
    pub end_minute: u16,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            days: default_quiet_days(),
            start_minute: 20 * 60,
            end_minute: 9 * 60,
        }
    }
}

impl QuietHours {
    pub fn is_valid(&self) -> bool {
        self.start_minute < 1440 && self.end_minute < 1440 && self.start_minute != self.end_minute
    }

    pub fn has_day(&self, day: u8) -> bool {
        self.days.contains(&day)
    }

    pub fn toggle_day(&mut self, day: u8) {
        if !(1..=7).contains(&day) {
            return;
        }
        if let Some(pos) = self.days.iter().position(|&d| d == day) {
            self.days.remove(pos);
        } else {
            self.days.push(day);
            self.days.sort_unstable();
            self.days.dedup();
        }
    }

    pub fn set_days(&mut self, days: impl IntoIterator<Item = u8>) {
        let mut next: Vec<u8> = days.into_iter().filter(|d| (1..=7).contains(d)).collect();
        next.sort_unstable();
        next.dedup();
        self.days = next;
    }

    pub fn format_minutes(minutes: u16) -> String {
        let clamped = minutes.min(23 * 60 + 59);
        format!("{:02}:{:02}", clamped / 60, clamped % 60)
    }

    pub fn parse_hm(raw: &str) -> Option<u16> {
        let mut parts = raw.trim().split(':');
        let h: u16 = parts.next()?.trim().parse().ok()?;
        let m: u16 = parts.next()?.trim().parse().ok()?;
        if parts.next().is_some() || h >= 24 || m >= 60 {
            return None;
        }
        Some(h * 60 + m)
    }

    pub fn is_quiet_at_local(&self, weekday_1_to_7: u8, minute_of_day: u16) -> bool {
        if !self.enabled || !self.is_valid() || !self.days.contains(&weekday_1_to_7) {
            return false;
        }
        let (s, e) = (self.start_minute, self.end_minute);
        if s < e {
            minute_of_day >= s && minute_of_day < e
        } else {
            minute_of_day >= s || minute_of_day < e
        }
    }

    pub fn is_quiet_at(&self, now: DateTime<Utc>) -> bool {
        let local = now.with_timezone(&Local);
        let wd = local.weekday().number_from_monday() as u8;
        let m = (local.hour() * 60 + local.minute()) as u16;
        self.is_quiet_at_local(wd, m)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationDecision {
    Deliver,
    SuppressMutedChannel,
    SuppressFocusMode,
    SuppressQuietHours,
    SuppressFocusedActiveChannel,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NotificationPolicy {
    pub focus_mode: FocusModeState,
    pub quiet_hours: QuietHours,
    pub allow_direct_mentions_in_focus: bool,
}

impl NotificationPolicy {
    pub fn evaluate(
        &self,
        now: DateTime<Utc>,
        lvl: ChannelNotifyLevel,
        is_mention: bool,
        focused: bool,
    ) -> NotificationDecision {
        self.evaluate_full(now, lvl, is_mention, focused, false)
    }

    pub fn evaluate_full(
        &self,
        now: DateTime<Utc>,
        lvl: ChannelNotifyLevel,
        is_mention: bool,
        focused: bool,
        followed_thread: bool,
    ) -> NotificationDecision {
        use {ChannelNotifyLevel::*, NotificationDecision::*};
        if self.focus_mode.is_silencing(now) && !(self.allow_direct_mentions_in_focus && is_mention)
        {
            return SuppressFocusMode;
        }
        if self.quiet_hours.is_quiet_at(now) {
            return SuppressQuietHours;
        }
        if matches!(lvl, Nothing) {
            return SuppressMutedChannel;
        }
        if focused {
            return SuppressFocusedActiveChannel;
        }
        if followed_thread {
            return Deliver;
        }
        if matches!(lvl, Mentions) && !is_mention {
            return SuppressMutedChannel;
        }
        Deliver
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_respects_weekdays_cross_midnight_and_rejects_equal_endpoints() {
        let mut qh = QuietHours::default();
        assert!(!qh.enabled);
        assert_eq!(qh.days, vec![1, 2, 3, 4, 5]);
        assert_eq!(qh.start_minute, 20 * 60);
        assert_eq!(qh.end_minute, 9 * 60);
        assert!(qh.is_valid());
        assert!(!qh.is_quiet_at_local(1, 22 * 60));

        qh.enabled = true;
        assert!(qh.is_quiet_at_local(1, 20 * 60)); // Mon 20:00
        assert!(qh.is_quiet_at_local(1, 8 * 60 + 59)); // Mon 08:59 (cross-midnight)
        assert!(!qh.is_quiet_at_local(1, 9 * 60)); // Mon 09:00
        assert!(!qh.is_quiet_at_local(6, 22 * 60)); // Sat excluded

        qh.toggle_day(6);
        assert!(qh.has_day(6));
        assert!(qh.is_quiet_at_local(6, 22 * 60));

        qh.end_minute = qh.start_minute;
        assert!(!qh.is_valid());
        assert!(!qh.is_quiet_at_local(1, 20 * 60));

        assert_eq!(QuietHours::format_minutes(20 * 60), "20:00");
        assert_eq!(QuietHours::parse_hm("09:00"), Some(540));
        assert_eq!(QuietHours::parse_hm("24:00"), None);
    }

    #[test]
    fn notification_policy_matches_flutter_override_matrix() {
        assert_eq!(
            effective_channel_notify_level(Some("inherit"), false, true),
            ChannelNotifyLevel::Mentions
        );
        assert_eq!(
            effective_channel_notify_level(Some("inherit"), true, true),
            ChannelNotifyLevel::All
        );
        assert_eq!(
            effective_channel_notify_level(Some("none"), true, false),
            ChannelNotifyLevel::Nothing
        );

        let now = Utc::now();
        let policy = NotificationPolicy {
            focus_mode: FocusModeState {
                active: true,
                until: Some(now + Duration::minutes(30)),
            },
            quiet_hours: QuietHours::default(),
            allow_direct_mentions_in_focus: false,
        };
        assert_eq!(
            policy.evaluate(now, ChannelNotifyLevel::All, true, false),
            NotificationDecision::SuppressFocusMode
        );

        let idle_policy = NotificationPolicy::default();
        assert_eq!(
            idle_policy.evaluate(now, ChannelNotifyLevel::Mentions, false, false),
            NotificationDecision::SuppressMutedChannel
        );
        assert_eq!(
            idle_policy.evaluate_full(now, ChannelNotifyLevel::Mentions, false, false, true),
            NotificationDecision::Deliver
        );
        assert_eq!(
            idle_policy.evaluate_full(now, ChannelNotifyLevel::Nothing, true, false, true),
            NotificationDecision::SuppressMutedChannel
        );
    }

    #[test]
    fn legacy_quiet_hours_without_days_deserializes_to_all_seven_days() {
        let legacy: QuietHours =
            serde_json::from_str(r#"{"enabled":true,"start_minute":1320,"end_minute":480}"#)
                .expect("deserialize legacy QuietHours without days");
        assert_eq!(legacy.days, vec![1, 2, 3, 4, 5, 6, 7]);
        assert!(legacy.is_quiet_at_local(6, 23 * 60));
        assert!(legacy.is_quiet_at_local(7, 2 * 60));
        assert_eq!(QuietHours::default().days, vec![1, 2, 3, 4, 5]);
    }
}

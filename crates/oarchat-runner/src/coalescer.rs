use std::time::{Duration, Instant};

/// Matches Paseo's `AGENT_STREAM_COALESCE_DEFAULT_WINDOW_MS = 60` so high-rate token bursts
/// from Claude/Codex/Pi never flood WebSocket frames or trigger mobile layout thrashing.
pub const DEFAULT_COALESCE_WINDOW_MS: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoalescedChunk {
    AssistantText {
        agent_id: String,
        text: String,
    },
    ToolEvent {
        agent_id: String,
        tool_name: String,
        command: String,
        status: String,
        duration_ms: Option<u64>,
    },
    PermissionRequired {
        agent_id: String,
        permission_id: String,
        tool_name: String,
        command: String,
        cwd: String,
    },
    TurnComplete {
        agent_id: String,
        worked_secs: u64,
    },
}

pub struct StreamCoalescer {
    window: Duration,
    pending_agent_id: Option<String>,
    pending_text: String,
    opened_at: Option<Instant>,
}

impl StreamCoalescer {
    pub fn new(window_ms: u64) -> Self {
        Self {
            window: Duration::from_millis(window_ms.max(1)),
            pending_agent_id: None,
            pending_text: String::new(),
            opened_at: None,
        }
    }

    pub fn default_window() -> Self {
        Self::new(DEFAULT_COALESCE_WINDOW_MS)
    }

    /// Push a chunk into the coalescer. Returns zero, one, or two ready chunks to emit.
    pub fn push(&mut self, chunk: CoalescedChunk, now: Instant) -> Vec<CoalescedChunk> {
        let mut out = Vec::new();
        match chunk {
            CoalescedChunk::AssistantText { agent_id, text } => {
                if text.is_empty() {
                    return out;
                }
                let switching_agent = self
                    .pending_agent_id
                    .as_deref()
                    .is_some_and(|id| id != agent_id);
                if switching_agent {
                    if let Some(flushed) = self.flush() {
                        out.push(flushed);
                    }
                }
                if self.pending_agent_id.is_none() {
                    self.pending_agent_id = Some(agent_id);
                    self.opened_at = Some(now);
                }
                self.pending_text.push_str(&text);

                if self
                    .opened_at
                    .is_some_and(|t| now.saturating_duration_since(t) >= self.window)
                    || self.pending_text.len() >= 4096
                {
                    if let Some(flushed) = self.flush() {
                        out.push(flushed);
                    }
                }
            }
            non_text => {
                if let Some(flushed) = self.flush() {
                    out.push(flushed);
                }
                out.push(non_text);
            }
        }
        out
    }

    /// Flush buffered assistant text if the coalescing window has elapsed.
    pub fn flush_if_due(&mut self, now: Instant) -> Option<CoalescedChunk> {
        if self
            .opened_at
            .is_some_and(|t| now.saturating_duration_since(t) >= self.window)
        {
            self.flush()
        } else {
            None
        }
    }

    /// Immediately flush any buffered text.
    pub fn flush(&mut self) -> Option<CoalescedChunk> {
        let agent_id = self.pending_agent_id.take()?;
        self.opened_at = None;
        let text = std::mem::take(&mut self.pending_text);
        if text.is_empty() {
            None
        } else {
            Some(CoalescedChunk::AssistantText { agent_id, text })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_burst_tokens_within_60ms_and_flushes_on_tool_or_window() {
        let mut c = StreamCoalescer::default_window();
        let t0 = Instant::now();

        assert!(
            c.push(
                CoalescedChunk::AssistantText {
                    agent_id: "a1".into(),
                    text: "Hello ".into()
                },
                t0
            )
            .is_empty()
        );
        assert!(
            c.push(
                CoalescedChunk::AssistantText {
                    agent_id: "a1".into(),
                    text: "OarChat".into()
                },
                t0 + Duration::from_millis(20)
            )
            .is_empty()
        );
        assert!(c.flush_if_due(t0 + Duration::from_millis(59)).is_none());

        let flushed = c.flush_if_due(t0 + Duration::from_millis(60)).unwrap();
        assert_eq!(
            flushed,
            CoalescedChunk::AssistantText {
                agent_id: "a1".into(),
                text: "Hello OarChat".into()
            }
        );

        // Tool event flushes pending assistant text first so ordering is preserved.
        c.push(
            CoalescedChunk::AssistantText {
                agent_id: "a1".into(),
                text: "Running tests...".into(),
            },
            t0 + Duration::from_millis(70),
        );
        let emitted = c.push(
            CoalescedChunk::ToolEvent {
                agent_id: "a1".into(),
                tool_name: "Shell".into(),
                command: "cargo test".into(),
                status: "running".into(),
                duration_ms: None,
            },
            t0 + Duration::from_millis(75),
        );
        assert_eq!(emitted.len(), 2);
        assert!(matches!(emitted[0], CoalescedChunk::AssistantText { .. }));
        assert!(matches!(emitted[1], CoalescedChunk::ToolEvent { .. }));
    }
}

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

const ACK_BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];
#[derive(Default)]
struct Histogram {
    buckets: [u64; 12],
    sum: f64,
    count: u64,
}
#[derive(Default)]
pub struct Metrics {
    ws_connections_active: AtomicI64,
    messages_created_total: AtomicU64,
    ack_latency: Mutex<Histogram>,
    slow_ack_total: AtomicU64,
    http_requests: Mutex<HashMap<(String, String, u16), u64>>,
}

impl Metrics {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn ws_connection(self: &Arc<Self>) -> WsConnectionGuard {
        self.ws_connections_active.fetch_add(1, Relaxed);
        WsConnectionGuard {
            metrics: Arc::clone(self),
        }
    }
    pub fn active_ws_connections(&self) -> i64 {
        self.ws_connections_active.load(Relaxed)
    }
    pub fn record_message(&self, _cid: Uuid) {
        self.messages_created_total.fetch_add(1, Relaxed);
    }
    pub fn record_ack_latency(&self, s: f64) {
        self.record_ack_latency_with_threshold(s, 500);
    }
    pub fn record_ack_latency_with_threshold(&self, s: f64, thr_ms: u64) {
        let mut h = lock(&self.ack_latency);
        h.buckets[ACK_BUCKETS.iter().position(|b| s <= *b).unwrap_or(11)] += 1;
        h.sum += s;
        h.count += 1;
        drop(h);
        if s > (thr_ms.max(1) as f64) / 1000.0 {
            self.slow_ack_total.fetch_add(1, Relaxed);
        }
    }
    pub fn record_http(&self, m: &str, path: &str, st: u16) {
        const MAX_HTTP_METRICS_KEYS: usize = 4096;
        let method = match m {
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" => m,
            _ => "OTHER",
        };
        let norm = path
            .split('/')
            .map(|s| {
                if Uuid::parse_str(s).is_ok() || s.parse::<i64>().is_ok() {
                    ":id"
                } else {
                    s
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        let key = (method.to_string(), norm, st);
        let mut map = lock(&self.http_requests);
        if map.contains_key(&key) || map.len() < MAX_HTTP_METRICS_KEYS {
            *map.entry(key).or_insert(0) += 1;
        } else {
            *map.entry(("OTHER".to_string(), "/:overflow".to_string(), 0))
                .or_insert(0) += 1;
        }
    }
    pub fn render(&self) -> String {
        let mut o = format!(
            "# HELP oarchat_ws_connections_active Active WebSocket connections.\n# TYPE oarchat_ws_connections_active gauge\noarchat_ws_connections_active {}\n# HELP oarchat_messages_created_total Total messages created.\n# TYPE oarchat_messages_created_total counter\noarchat_messages_created_total {}\n",
            self.active_ws_connections(),
            self.messages_created_total.load(Relaxed),
        );
        o.push_str("# HELP oarchat_ack_latency_seconds WebSocket message.send to ack latency.\n# TYPE oarchat_ack_latency_seconds histogram\n");
        {
            let (h, mut cum) = (lock(&self.ack_latency), 0_u64);
            for (i, b) in ACK_BUCKETS.iter().enumerate() {
                cum += h.buckets[i];
                let _ = writeln!(o, "oarchat_ack_latency_seconds_bucket{{le=\"{b}\"}} {cum}");
            }
            cum += h.buckets[11];
            let _ = writeln!(
                o,
                "oarchat_ack_latency_seconds_bucket{{le=\"+Inf\"}} {cum}\noarchat_ack_latency_seconds_sum {}\noarchat_ack_latency_seconds_count {}",
                h.sum, h.count
            );
        }
        o.push_str("# HELP oarchat_http_requests_total HTTP requests.\n# TYPE oarchat_http_requests_total counter\n");
        let mut reqs: Vec<_> = lock(&self.http_requests)
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        reqs.sort();
        for ((m, p, st), n) in reqs {
            let _ = writeln!(
                o,
                "oarchat_http_requests_total{{method=\"{}\",path=\"{}\",status=\"{st}\"}} {n}",
                esc(&m),
                esc(&p)
            );
        }
        let _ = writeln!(
            o,
            "# HELP oarchat_slow_ack_total Acks slower than 500ms.\n# TYPE oarchat_slow_ack_total counter\noarchat_slow_ack_total {}",
            self.slow_ack_total.load(Relaxed)
        );
        o
    }
}

pub struct WsConnectionGuard {
    metrics: Arc<Metrics>,
}
impl Drop for WsConnectionGuard {
    fn drop(&mut self) {
        self.metrics.ws_connections_active.fetch_sub(1, Relaxed);
    }
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}
fn esc(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_required_metric_names() {
        let metrics = Metrics::new();
        let channel_id = Uuid::new_v4();
        metrics.record_message(channel_id);
        metrics.record_ack_latency(0.042);
        metrics.record_http(
            "GET",
            "/v1/channels/00000000-0000-0000-0000-000000000000/messages",
            200,
        );
        let output = metrics.render();
        assert!(output.contains("oarchat_ws_connections_active"));
        assert!(output.contains("oarchat_messages_created_total 1"));
        assert!(!output.contains("channel="));
        assert!(!output.contains(&channel_id.to_string()));
        assert!(output.contains("oarchat_ack_latency_seconds_bucket"));
        assert!(output.contains("oarchat_http_requests_total{method=\"GET\""));
        assert!(output.contains("oarchat_slow_ack_total"));
        assert!(output.contains("path=\"/v1/channels/:id/messages\""));
    }

    #[test]
    fn slow_ack_respects_configured_threshold_ms() {
        let metrics = Metrics::new();
        metrics.record_ack_latency_with_threshold(0.15, 200);
        assert!(metrics.render().contains("oarchat_slow_ack_total 0"));
        metrics.record_ack_latency_with_threshold(0.15, 100);
        assert!(metrics.render().contains("oarchat_slow_ack_total 1"));
    }
}

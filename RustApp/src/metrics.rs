//! Shared diagnostics for the active audio connection.
//!
//! The audio callback publishes buffer levels and inserted silence with relaxed atomics.
//! Only the receiver and UI lock the packet statistics.

use std::{
    mem,
    sync::{
        Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) const SPIKE_THRESHOLD_MS: u64 = 50;

#[derive(Debug, Clone, Copy, Default)]
pub struct MetricsSnapshot {
    pub has_data: bool,
    pub buffered_ms: f32,
    pub configured_target_ms: f32,
    pub effective_target_ms: f32,
    /// Silence inserted due to buffer shortages since the previous refresh.
    pub buffer_silence_ms: f64,
    pub spikes: Option<SpikeStats>,
    /// Cumulative sequence gaps when the transport reports them.
    pub lost_packets: Option<u64>,
}

impl MetricsSnapshot {
    pub fn extra_buffer_ms(&self) -> f32 {
        (self.effective_target_ms - self.configured_target_ms).max(0.0)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SpikeStats {
    pub per_sec: f64,
    pub avg_ms: f64,
    pub max_ms: f64,
}

#[derive(Debug)]
struct PacketWindow {
    started_at: Instant,
    spike_count: u64,
    spike_duration: Duration,
    max_spike: Duration,
}

impl Default for PacketWindow {
    fn default() -> Self {
        Self {
            started_at: Instant::now(),
            spike_count: 0,
            spike_duration: Duration::ZERO,
            max_spike: Duration::ZERO,
        }
    }
}

#[derive(Debug, Default)]
struct NetworkMetrics {
    last_packet_at: Option<Instant>,
    lost_packets: Option<u64>,
    window: PacketWindow,
}

#[derive(Debug, Default)]
pub struct StreamMetrics {
    buffered_ms_x10: AtomicU32,
    configured_target_ms_x10: AtomicU32,
    effective_target_ms_x10: AtomicU32,
    window_buffer_silence_ns: AtomicU64,
    network: Mutex<NetworkMetrics>,
}

impl StreamMetrics {
    pub fn new(track_packet_loss: bool) -> Self {
        Self {
            network: Mutex::new(NetworkMetrics {
                lost_packets: track_packet_loss.then_some(0),
                ..NetworkMetrics::default()
            }),
            ..Self::default()
        }
    }

    fn lock_network(&self) -> std::sync::MutexGuard<'_, NetworkMetrics> {
        self.network
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn record_packet(&self) {
        self.record_packet_at(Instant::now());
    }

    fn record_packet_at(&self, now: Instant) {
        let mut network = self.lock_network();
        if let Some(previous) = network.last_packet_at.replace(now) {
            let gap = now.saturating_duration_since(previous);
            if gap > Duration::from_millis(SPIKE_THRESHOLD_MS) {
                let window = &mut network.window;
                window.spike_count += 1;
                window.spike_duration = window.spike_duration.saturating_add(gap);
                window.max_spike = window.max_spike.max(gap);
            }
        }
    }

    pub fn record_lost_packets(&self, lost: u32) {
        let mut network = self.lock_network();
        if let Some(total) = &mut network.lost_packets {
            *total = total.saturating_add(u64::from(lost));
        }
    }

    /// Called by the receiver before it goes back to listening for another stream.
    pub fn reset_network(&self) {
        let mut network = self.lock_network();
        *network = NetworkMetrics {
            lost_packets: network.lost_packets.map(|_| 0),
            ..NetworkMetrics::default()
        };
    }

    /// Begin a fresh display window while keeping the connection totals.
    pub fn start_window(&self) {
        let mut network = self.lock_network();
        network.window = PacketWindow::default();
        self.window_buffer_silence_ns.swap(0, Ordering::Relaxed);
    }

    pub fn record_playout(
        &self,
        buffered_frames: usize,
        configured_target_frames: usize,
        effective_target_frames: usize,
        silence_frames: usize,
        sample_rate: f64,
    ) {
        if !sample_rate.is_finite() || sample_rate <= 0.0 {
            return;
        }
        let scale = 10_000.0 / sample_rate;
        self.buffered_ms_x10
            .store(frames_to_ms_x10(buffered_frames, scale), Ordering::Relaxed);
        self.configured_target_ms_x10.store(
            frames_to_ms_x10(configured_target_frames, scale),
            Ordering::Relaxed,
        );
        self.effective_target_ms_x10.store(
            frames_to_ms_x10(effective_target_frames, scale),
            Ordering::Relaxed,
        );
        if silence_frames > 0 {
            let silence_ns = (silence_frames as f64 * 1_000_000_000.0 / sample_rate).round() as u64;
            self.window_buffer_silence_ns
                .fetch_add(silence_ns, Ordering::Relaxed);
        }
    }

    pub fn take_snapshot(&self) -> MetricsSnapshot {
        let (has_data, lost_packets, window, elapsed_secs, silence_ns) = {
            let mut network = self.lock_network();
            let window = mem::take(&mut network.window);
            let elapsed_secs = network
                .window
                .started_at
                .saturating_duration_since(window.started_at);
            (
                network.last_packet_at.is_some(),
                network.lost_packets,
                window,
                elapsed_secs.as_secs_f64(),
                self.window_buffer_silence_ns.swap(0, Ordering::Relaxed),
            )
        };
        let rate = |count: u64| {
            if elapsed_secs > 0.0 {
                count as f64 / elapsed_secs
            } else {
                0.0
            }
        };

        MetricsSnapshot {
            has_data,
            buffered_ms: self.buffered_ms_x10.load(Ordering::Relaxed) as f32 / 10.0,
            configured_target_ms: self.configured_target_ms_x10.load(Ordering::Relaxed) as f32
                / 10.0,
            effective_target_ms: self.effective_target_ms_x10.load(Ordering::Relaxed) as f32 / 10.0,
            buffer_silence_ms: silence_ns as f64 / 1_000_000.0,
            spikes: (window.spike_count > 0).then(|| SpikeStats {
                per_sec: rate(window.spike_count),
                avg_ms: window.spike_duration.as_secs_f64() * 1_000.0 / window.spike_count as f64,
                max_ms: window.max_spike.as_secs_f64() * 1_000.0,
            }),
            lost_packets,
        }
    }
}

fn frames_to_ms_x10(frames: usize, scale: f64) -> u32 {
    ((frames as f64) * scale).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_spike_durations_and_keeps_loss_across_windows() {
        let metrics = StreamMetrics::new(true);
        let start = Instant::now();
        for elapsed_ms in [0, 5, 55, 155, 305] {
            metrics.record_packet_at(start + Duration::from_millis(elapsed_ms));
        }
        metrics.record_lost_packets(51);

        let snapshot = metrics.take_snapshot();
        assert!(snapshot.has_data);
        assert_eq!(snapshot.lost_packets, Some(51));
        let spikes = snapshot.spikes.unwrap();
        assert_eq!(spikes.avg_ms, 125.0);
        assert_eq!(spikes.max_ms, 150.0);

        metrics.record_packet_at(start + Duration::from_millis(310));
        let snapshot = metrics.take_snapshot();
        assert!(snapshot.spikes.is_none());
        assert_eq!(snapshot.lost_packets, Some(51));
    }

    #[test]
    fn a_reconnected_stream_starts_without_old_loss_or_packet_timing() {
        let metrics = StreamMetrics::new(true);
        let start = Instant::now();
        metrics.record_packet_at(start);
        metrics.record_packet_at(start + Duration::from_millis(200));
        metrics.record_lost_packets(7);

        metrics.reset_network();
        assert!(!metrics.take_snapshot().has_data);

        metrics.record_packet_at(start + Duration::from_secs(5));
        let snapshot = metrics.take_snapshot();
        assert!(snapshot.has_data);
        assert_eq!(snapshot.lost_packets, Some(0));
        assert!(snapshot.spikes.is_none());
    }

    #[test]
    fn tracks_playout_levels_and_ignores_invalid_inputs() {
        let metrics = StreamMetrics::new(false);
        for invalid_rate in [0.0, f64::NAN, -48_000.0] {
            metrics.record_playout(1920, 1920, 2400, 480, invalid_rate);
        }
        let snapshot = metrics.take_snapshot();
        assert_eq!(snapshot.buffered_ms, 0.0);
        assert_eq!(snapshot.buffer_silence_ms, 0.0);

        metrics.record_playout(1968, 1920, 2640, 480, 48_000.0);
        metrics.record_playout(1968, 1920, 2640, 240, 48_000.0);
        let snapshot = metrics.take_snapshot();
        assert_eq!(snapshot.buffered_ms, 41.0);
        assert_eq!(snapshot.configured_target_ms, 40.0);
        assert_eq!(snapshot.effective_target_ms, 55.0);
        assert_eq!(snapshot.extra_buffer_ms(), 15.0);
        assert_eq!(snapshot.lost_packets, None);
        assert_eq!(snapshot.buffer_silence_ms, 15.0);
        assert_eq!(metrics.take_snapshot().buffer_silence_ms, 0.0);

        metrics.record_playout(1968, 1920, 2640, 480, 48_000.0);
        metrics.start_window();
        assert_eq!(metrics.take_snapshot().buffer_silence_ms, 0.0);
    }
}

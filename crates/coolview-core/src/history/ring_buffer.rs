use std::collections::VecDeque;

use crate::model::HistoryPoint;

/// Default ring buffer capacity: 1 hour at 1 Hz sampling.
pub const DEFAULT_HISTORY_CAPACITY: usize = 3600;

/// Fixed-capacity in-memory ring buffer storing recent [`HistoryPoint`] telemetry samples
/// for Time-Machine hover scrubbing and multi-window performance charts.
#[derive(Debug, Clone)]
pub struct HistoryStore {
    points: VecDeque<HistoryPoint>,
    capacity: usize,
}

impl Default for HistoryStore {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_CAPACITY)
    }
}

impl HistoryStore {
    /// Creates a new [`HistoryStore`] with the given maximum capacity.
    ///
    /// A capacity of `0` is clamped to `1` so the store can always retain at least the
    /// most recent sample.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            points: VecDeque::with_capacity(capacity.min(4096)),
            capacity,
        }
    }

    /// Creates a new [`HistoryStore`] with [`DEFAULT_HISTORY_CAPACITY`] (3600 points).
    pub fn with_default_capacity() -> Self {
        Self::default()
    }

    /// Returns the maximum number of points this buffer retains.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Appends a new [`HistoryPoint`], evicting the oldest point if at capacity.
    pub fn push(&mut self, point: HistoryPoint) {
        if self.points.len() >= self.capacity {
            self.points.pop_front();
        }
        self.points.push_back(point);
    }

    /// Returns the number of stored history points.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Returns `true` if no history points have been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Removes all stored history points.
    pub fn clear(&mut self) {
        self.points.clear();
    }

    /// Returns a reference to the most recently pushed [`HistoryPoint`].
    pub fn latest(&self) -> Option<&HistoryPoint> {
        self.points.back()
    }

    /// Returns all points whose `timestamp_ms >= min_timestamp_ms`, preserving chronological order.
    pub fn points_since(&self, min_timestamp_ms: u64) -> Vec<HistoryPoint> {
        let start_idx = self
            .points
            .partition_point(|p| p.timestamp_ms < min_timestamp_ms);
        self.points.iter().skip(start_idx).cloned().collect()
    }

    /// Returns a cloned snapshot of all points in chronological order.
    pub fn all_points(&self) -> Vec<HistoryPoint> {
        self.points.iter().cloned().collect()
    }

    /// Iterates over stored points in chronological order without cloning.
    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, HistoryPoint> {
        self.points.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PsiMetrics;

    fn make_point(ts: u64, cpu: f32) -> HistoryPoint {
        HistoryPoint {
            timestamp_ms: ts,
            cpu_total_pct: cpu,
            cpu_kernel_pct: cpu * 0.25,
            mem_used_bytes: 8 * 1024 * 1024 * 1024,
            mem_total_bytes: 32 * 1024 * 1024 * 1024,
            gpu_total_pct: Some(15.0),
            gpu_temp_c: Some(48.0),
            disk_total_bps: 1024,
            disk_read_bps: 768,
            disk_write_bps: 256,
            net_rx_bps: 2048,
            net_tx_bps: 512,
            psi: PsiMetrics::default(),
            top_processes: Vec::new(),
        }
    }

    #[test]
    fn empty_store_behavior() {
        let store = HistoryStore::new(10);
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert_eq!(store.capacity(), 10);
        assert!(store.latest().is_none());
        assert!(store.all_points().is_empty());
        assert!(store.points_since(0).is_empty());
    }

    #[test]
    fn capacity_eviction_keeps_newest_points() {
        let mut store = HistoryStore::new(3);
        for i in 1..=5 {
            store.push(make_point(i * 1000, i as f32 * 10.0));
        }

        assert_eq!(store.len(), 3);
        let all = store.all_points();
        let timestamps: Vec<u64> = all.iter().map(|p| p.timestamp_ms).collect();
        assert_eq!(timestamps, vec![3000, 4000, 5000]);
        assert_eq!(store.latest().map(|p| p.timestamp_ms), Some(5000));
    }

    #[test]
    fn points_since_returns_inclusive_range() {
        let mut store = HistoryStore::new(10);
        for i in 1..=6 {
            store.push(make_point(i * 1000, 20.0));
        }

        let recent = store.points_since(4000);
        let timestamps: Vec<u64> = recent.iter().map(|p| p.timestamp_ms).collect();
        assert_eq!(timestamps, vec![4000, 5000, 6000]);

        let all_from_zero = store.points_since(0);
        assert_eq!(all_from_zero.len(), 6);

        let none_future = store.points_since(99_000);
        assert!(none_future.is_empty());
    }

    #[test]
    fn zero_capacity_clamps_to_one() {
        let mut store = HistoryStore::new(0);
        assert_eq!(store.capacity(), 1);
        store.push(make_point(1000, 10.0));
        store.push(make_point(2000, 20.0));
        assert_eq!(store.len(), 1);
        assert_eq!(store.latest().map(|p| p.timestamp_ms), Some(2000));
    }
}

//! Bounded, non-blocking 16 kHz mono `f32` PCM ring buffer.

/// Bounded FIFO ring buffer for 16 kHz mono `f32` PCM audio samples.
///
/// Allocates its backing storage once in [`PcmRingBuffer::new`]. Pushing never
/// allocates or blocks; if the buffer is full, the oldest samples are dropped
/// and counted in [`PcmRingBuffer::dropped_samples`].
#[derive(Debug, Clone)]
pub struct PcmRingBuffer {
    buf: Vec<f32>,
    capacity: usize,
    head: usize,
    len: usize,
    dropped_samples: u64,
}

impl PcmRingBuffer {
    /// Creates a new ring buffer with fixed sample `capacity`.
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: vec![0.0; capacity],
            capacity,
            head: 0,
            len: 0,
            dropped_samples: 0,
        }
    }

    /// Fixed maximum number of samples this buffer can hold.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of unread samples currently stored.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no unread samples are stored.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Total number of samples dropped due to overflow.
    pub fn dropped_samples(&self) -> u64 {
        self.dropped_samples
    }

    /// Appends `samples` without allocating, dropping the oldest samples on overflow.
    pub fn push_slice(&mut self, samples: &[f32]) {
        if self.capacity == 0 {
            self.dropped_samples = self.dropped_samples.saturating_add(samples.len() as u64);
            return;
        }

        if samples.len() >= self.capacity {
            let dropped_incoming = samples.len() - self.capacity;
            self.dropped_samples = self
                .dropped_samples
                .saturating_add((self.len + dropped_incoming) as u64);
            self.buf.copy_from_slice(&samples[dropped_incoming..]);
            self.head = 0;
            self.len = self.capacity;
            return;
        }

        let total = self.len + samples.len();
        if total > self.capacity {
            let overflow = total - self.capacity;
            self.head = (self.head + overflow) % self.capacity;
            self.len -= overflow;
            self.dropped_samples = self.dropped_samples.saturating_add(overflow as u64);
        }

        let tail = (self.head + self.len) % self.capacity;
        let first_part = (self.capacity - tail).min(samples.len());
        self.buf[tail..tail + first_part].copy_from_slice(&samples[..first_part]);
        let second_part = samples.len() - first_part;
        if second_part > 0 {
            self.buf[..second_part].copy_from_slice(&samples[first_part..]);
        }
        self.len += samples.len();
    }

    /// Reads up to `out.len()` oldest samples into `out`, returning the count read.
    pub fn pop_into(&mut self, out: &mut [f32]) -> usize {
        let count = self.len.min(out.len());
        if count == 0 {
            return 0;
        }

        let first_part = (self.capacity - self.head).min(count);
        out[..first_part].copy_from_slice(&self.buf[self.head..self.head + first_part]);
        let second_part = count - first_part;
        if second_part > 0 {
            out[first_part..count].copy_from_slice(&self.buf[..second_part]);
        }

        self.head = (self.head + count) % self.capacity;
        self.len -= count;
        count
    }

    /// Clears all buffered samples while preserving `dropped_samples`.
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_and_pop_preserves_fifo_order_across_wraparound() {
        let mut ring = PcmRingBuffer::new(4);
        ring.push_slice(&[1.0, 2.0, 3.0]);
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.dropped_samples(), 0);

        let mut out = [0.0; 2];
        assert_eq!(ring.pop_into(&mut out), 2);
        assert_eq!(out, [1.0, 2.0]);
        assert_eq!(ring.len(), 1);

        // Push 3 more samples -> wraps around internal storage without overflow
        ring.push_slice(&[4.0, 5.0, 6.0]);
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.dropped_samples(), 0);

        let mut all = [0.0; 6];
        assert_eq!(ring.pop_into(&mut all), 4);
        assert_eq!(&all[..4], &[3.0, 4.0, 5.0, 6.0]);
        assert!(ring.is_empty());
    }

    #[test]
    fn push_overflow_drops_oldest_samples_and_tracks_dropped_count() {
        let mut ring = PcmRingBuffer::new(4);
        ring.push_slice(&[1.0, 2.0, 3.0]);
        ring.push_slice(&[4.0, 5.0, 6.0]);

        assert_eq!(ring.len(), 4);
        assert_eq!(ring.dropped_samples(), 2);

        let mut out = [0.0; 4];
        assert_eq!(ring.pop_into(&mut out), 4);
        assert_eq!(out, [3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn push_larger_than_capacity_retains_latest_samples_and_counts_dropped() {
        let mut ring = PcmRingBuffer::new(3);
        ring.push_slice(&[10.0, 20.0]);
        ring.push_slice(&[1.0, 2.0, 3.0, 4.0, 5.0]);

        assert_eq!(ring.len(), 3);
        // 2 existing + 2 oldest of the 5 incoming = 4 dropped
        assert_eq!(ring.dropped_samples(), 4);

        let mut out = [0.0; 3];
        assert_eq!(ring.pop_into(&mut out), 3);
        assert_eq!(out, [3.0, 4.0, 5.0]);
    }

    #[test]
    fn zero_capacity_buffer_drops_all_samples_without_panicking() {
        let mut ring = PcmRingBuffer::new(0);
        ring.push_slice(&[1.0, 2.0]);
        assert_eq!(ring.capacity(), 0);
        assert_eq!(ring.len(), 0);
        assert_eq!(ring.dropped_samples(), 2);

        let mut out = [0.0; 2];
        assert_eq!(ring.pop_into(&mut out), 0);
    }

    #[test]
    fn clear_resets_len_while_preserving_dropped_samples() {
        let mut ring = PcmRingBuffer::new(2);
        ring.push_slice(&[1.0, 2.0, 3.0]);
        assert_eq!(ring.dropped_samples(), 1);

        ring.clear();
        assert!(ring.is_empty());
        assert_eq!(ring.len(), 0);
        assert_eq!(ring.dropped_samples(), 1);
    }
}

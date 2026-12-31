//! Fixed-capacity SPSC hop rings split into independent producer/consumer ends.
//!
//! The audio thread owns only `HopProducer`s; the analysis thread owns the
//! `HopConsumer`s plus the FFT planner, so meter snapshots never contend with
//! the `dsp` lock.

use std::sync::atomic::{AtomicU64, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::frame::HOP_SAMPLES;

/// Number of hops buffered for the pre/post spectrum analyzer (10 ms each).
pub const METER_RING_CAPACITY: usize = 64;
/// Number of hops buffered per active processing stage (320 ms at 10 ms/hop).
pub const STAGE_METER_RING_CAPACITY: usize = 32;

#[derive(Debug)]
pub struct HopProducer {
    producer: Producer<[f32; HOP_SAMPLES]>,
    dropped: AtomicU64,
}

#[derive(Debug)]
pub struct HopConsumer {
    consumer: Consumer<[f32; HOP_SAMPLES]>,
    dropped: AtomicU64,
}

/// Create one fixed-capacity SPSC hop channel.
pub fn hop_channel(capacity: usize) -> (HopProducer, HopConsumer) {
    let (producer, consumer) = RingBuffer::new(capacity);
    (
        HopProducer {
            producer,
            dropped: AtomicU64::new(0),
        },
        HopConsumer {
            consumer,
            dropped: AtomicU64::new(0),
        },
    )
}

/// Create a matched pre/post hop producer pair and their consumer pair.
pub fn hop_pair() -> (HopProducer, HopProducer, HopConsumer, HopConsumer) {
    let (pre_p, pre_c) = hop_channel(METER_RING_CAPACITY);
    let (post_p, post_c) = hop_channel(METER_RING_CAPACITY);
    (pre_p, post_p, pre_c, post_c)
}

impl HopProducer {
    /// Non-blocking push; full ring drops the hop and increments the counter.
    pub fn push_hop(&mut self, hop: &[f32; HOP_SAMPLES]) {
        if self.producer.push(*hop).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl HopConsumer {
    pub fn drain(&mut self, mut f: impl FnMut(&[f32; HOP_SAMPLES])) -> usize {
        let mut n = 0;
        while let Ok(hop) = self.consumer.pop() {
            f(&hop);
            n += 1;
        }
        n
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn reset(&mut self) {
        while self.consumer.pop().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_ring_drops_without_blocking() {
        let (mut pre, mut post, mut pre_c, mut post_c) = hop_pair();
        for _ in 0..METER_RING_CAPACITY + 5 {
            pre.push_hop(&[0.1; HOP_SAMPLES]);
            post.push_hop(&[0.1; HOP_SAMPLES]);
        }
        assert_eq!(pre.dropped(), 5);
        assert_eq!(post.dropped(), 5);
        assert_eq!(pre_c.drain(|_| {}), METER_RING_CAPACITY);
        assert_eq!(post_c.drain(|_| {}), METER_RING_CAPACITY);
    }
}

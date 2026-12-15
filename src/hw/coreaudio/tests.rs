use super::*;

mod stop_silence_tests {
    use super::*;
    use std::time::Instant;

    fn test_context(
        capacity: usize,
        _wait_timeout: Duration,
    ) -> (OutputCallbackContext, Producer<f32>) {
        let (producer, consumer) = RingBuffer::<f32>::new(capacity);
        let context = OutputCallbackContext {
            shared: Arc::new(OutputShared {
                gate: Mutex::new(()),
                condvar: Condvar::new(),
                stopped: AtomicBool::new(false),
                playing: AtomicBool::new(false),
                xruns: AtomicUsize::new(0),
            }),
            consumer,
            scratch: RefCell::new(Vec::new()),
            layouts: RefCell::new(Vec::with_capacity(2)),
            last_sample_time: Cell::new(None),
        };
        (context, producer)
    }

    struct TestBuffer(*mut f32, usize);

    impl Drop for TestBuffer {
        fn drop(&mut self) {
            // SAFETY: these are the pointer and length of the boxed slice
            // leaked in `make_abl`, and this guard is its unique owner.
            unsafe {
                drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                    self.0, self.1,
                )));
            }
        }
    }

    /// One interleaved HAL buffer filled with a 7.0 sentinel so tests can
    /// detect both unwritten and stale regions.
    fn make_abl(frames: usize, channels: usize) -> (AudioBufferList, *mut f32, usize, TestBuffer) {
        let len = frames.saturating_mul(channels);
        let storage = vec![7.0_f32; len].into_boxed_slice();
        let ptr = Box::into_raw(storage).cast::<f32>();
        let list = AudioBufferList {
            m_number_buffers: 1,
            m_buffers: [AudioBuffer {
                m_number_channels: channels as u32,
                m_data_byte_size: (len.saturating_mul(4)) as u32,
                m_data: ptr.cast::<c_void>(),
            }],
        };
        (list, ptr, len, TestBuffer(ptr, len))
    }

    unsafe fn read_abl(ptr: *const f32, len: usize) -> Vec<f32> {
        unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
    }

    #[test]
    fn starved_callback_emits_silence_immediately_when_not_playing() {
        let (mut context, _producer) = test_context(4096, Duration::from_secs(5));
        let (mut list, ptr, len, _storage) = make_abl(64, 2);
        let start = Instant::now();
        fill_output_buffers(&mut context, 64, &mut list);
        assert!(
            start.elapsed() < Duration::from_millis(250),
            "starved callback blocked the HAL thread for {:?}",
            start.elapsed()
        );
        let out = unsafe { read_abl(ptr, len) };
        assert!(out.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn starved_callback_never_waits_while_playing() {
        let (mut context, _producer) = test_context(4096, Duration::from_millis(150));
        context.shared.playing.store(true, Ordering::Release);
        let (mut list, ptr, len, _storage) = make_abl(64, 2);
        let start = Instant::now();
        fill_output_buffers(&mut context, 64, &mut list);
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "playing callback waited for engine data for {:?}",
            start.elapsed()
        );
        let out = unsafe { read_abl(ptr, len) };
        assert!(out.iter().all(|sample| *sample == 0.0));
        assert_eq!(context.shared.xruns.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn input_overflow_drops_complete_frames_without_locking_the_consumer() {
        let (producer, consumer) = RingBuffer::<f32>::new(4);
        let shared = Arc::new(InputShared {
            consumer: Mutex::new(consumer),
            overflow_drops: AtomicUsize::new(0),
            xruns: AtomicUsize::new(0),
        });
        let mut context = InputCallbackContext {
            shared: shared.clone(),
            producer,
            scratch: RefCell::new(Vec::with_capacity(4)),
            layouts: RefCell::new(Vec::with_capacity(2)),
            last_sample_time: Cell::new(None),
        };
        context.producer.push(1.0).unwrap();
        context.producer.push(2.0).unwrap();
        let (mut list, _, _, _storage) = make_abl(2, 2);
        let first = list.m_buffers[0].m_data.cast::<f32>();
        unsafe {
            *first = 3.0;
            *first.add(1) = 4.0;
            *first.add(2) = 5.0;
            *first.add(3) = 6.0;
        }
        push_input_buffers(&mut context, 2, &mut list);
        assert_eq!(shared.overflow_drops.load(Ordering::Relaxed), 1);
        assert_eq!(shared.xruns.load(Ordering::Relaxed), 1);
        let mut consumer = shared.consumer.lock().unwrap();
        let samples: Vec<f32> = (0..4).map(|_| consumer.pop().unwrap()).collect();
        assert_eq!(samples, [1.0, 2.0, 3.0, 4.0]);
        assert!(consumer.pop().is_err());
    }

    #[test]
    fn underrun_preserves_partial_frame_for_next_callback() {
        let (mut context, mut producer) = test_context(8, Duration::ZERO);
        context.shared.playing.store(true, Ordering::Release);
        let (mut list, ptr, len, _storage) = make_abl(2, 2);
        // Simulate preemption between publishing the left and right samples.
        for sample in [1.0, 2.0, 3.0] {
            producer.push(sample).unwrap();
        }
        fill_output_buffers(&mut context, 2, &mut list);
        assert_eq!(unsafe { read_abl(ptr, len) }, [1.0, 2.0, 0.0, 0.0]);
        assert_eq!(context.shared.xruns.load(Ordering::Relaxed), 1);
        for sample in [4.0, 5.0, 6.0] {
            producer.push(sample).unwrap();
        }
        fill_output_buffers(&mut context, 2, &mut list);
        assert_eq!(unsafe { read_abl(ptr, len) }, [3.0, 4.0, 5.0, 6.0]);
        assert_eq!(context.shared.xruns.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn drained_ring_never_repeats_stale_audio() {
        let (mut context, mut producer) = test_context(4096, Duration::from_secs(5));
        let (mut list, ptr, len, _storage) = make_abl(64, 2);
        for sample in std::iter::repeat_n(0.5_f32, 128) {
            producer.push(sample).expect("push into test ring");
        }
        fill_output_buffers(&mut context, 64, &mut list);
        // Ring now empty: the next callback must output silence, not
        // replay the previous period.
        fill_output_buffers(&mut context, 64, &mut list);
        let out = unsafe { read_abl(ptr, len) };
        assert!(
            out.iter().all(|sample| *sample == 0.0),
            "stale audio repeated after drain"
        );
    }

    #[test]
    fn ring_delivery_preserves_interleaved_order() {
        let (mut context, mut producer) = test_context(4096, Duration::from_secs(5));
        let (mut list, ptr, len, _storage) = make_abl(64, 2);
        let expected: Vec<f32> = (0..128).map(|i| i as f32 * 0.25).collect();
        for sample in &expected {
            producer.push(*sample).expect("push into test ring");
        }
        fill_output_buffers(&mut context, 64, &mut list);
        let out = unsafe { read_abl(ptr, len) };
        assert_eq!(out, expected);
        assert_eq!(context.shared.xruns.load(Ordering::Relaxed), 0);
    }
}

#[cfg(test)]
mod timestamp_tests {
    use super::*;

    #[test]
    fn steady_cadence_is_not_a_discontinuity() {
        let ts = [1000.0_f64, 0.0, 0.0, 0.0];
        let first = sample_time_discontinuity(None, ts.as_ptr().cast(), 512);
        assert!(!first.0);
        let ts_next = [1512.0_f64, 0.0, 0.0, 0.0];
        let second = sample_time_discontinuity(first.1, ts_next.as_ptr().cast(), 512);
        assert!(!second.0);
    }

    #[test]
    fn dropped_period_is_counted_as_discontinuity() {
        let first = sample_time_discontinuity(None, [1000.0_f64].as_ptr().cast(), 512);
        let jumped = sample_time_discontinuity(first.1, [2512.0_f64].as_ptr().cast(), 512);
        assert!(jumped.0);
        // Advance of 1512 where 512 was expected: 1000 frames unaccounted.
        assert_eq!(discontinuity_frames(1000.0, 2512.0, 512), 1000);
    }

    #[test]
    fn small_jitter_is_not_a_discontinuity() {
        // 8 frames of jitter around the expected 1512 advance stays far
        // under the 50% threshold.
        assert_eq!(discontinuity_frames(1000.0, 1520.0, 512), 0);
        assert!(!sample_time_discontinuity(Some(1000.0), [1520.0_f64].as_ptr().cast(), 512).0);
    }

    #[test]
    fn null_timestamp_keeps_last_and_reports_no_break() {
        let first = sample_time_discontinuity(None, [42.0_f64].as_ptr().cast(), 256);
        let (broke, last) = sample_time_discontinuity(first.1, ptr::null(), 256);
        assert!(!broke);
        assert_eq!(last, Some(42.0));
    }
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;

    #[test]
    fn period_bounds_round_floor_and_ceil() {
        let (min, max) = match device_period_frame_bounds_from_range(14.0, 96.2) {
            (Some(min), Some(max)) => (min, max),
            other => panic!("expected concrete bounds, got {other:?}"),
        };
        assert_eq!(min, 14);
        assert_eq!(max, 97);
    }

    #[test]
    fn period_bounds_reject_invalid_range() {
        assert_eq!(
            device_period_frame_bounds_from_range(0.0, 96.0),
            (None, None)
        );
        assert_eq!(
            device_period_frame_bounds_from_range(100.0, 50.0),
            (None, None)
        );
    }
}

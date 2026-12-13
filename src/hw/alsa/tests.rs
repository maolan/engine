use super::*;

mod mmap_tests {
    use super::*;

    #[test]
    fn partial_availability_waits_for_a_period_before_committing_across_ring_wrap() {
        use std::cell::Cell;

        // A USB update exposes only part of a 512-frame period. Poll wakes
        // when avail_min (512) is reached; mmap also splits at the ring end.
        let available = Cell::new(240usize);
        let waits = Cell::new(0);
        let mut commits = Vec::new();
        let frames = transfer_mmap_period(
            512,
            &AtomicBool::new(false),
            || Ok(available.get() as i64),
            || {
                waits.set(waits.get() + 1);
                available.set(512);
                Ok(true)
            },
            |offset, remaining| {
                let count = remaining.min(256).min(available.get());
                available.set(available.get() - count);
                commits.push((offset, count));
                Ok(count)
            },
        )
        .unwrap();
        assert_eq!(frames, 512);
        assert_eq!(waits.get(), 1);
        assert_eq!(commits, [(0, 256), (256, 256)]);
        assert_eq!(available.get(), 0);
    }

    #[test]
    fn stopping_while_waiting_for_a_period_does_not_commit_partial_data() {
        let stop = AtomicBool::new(false);
        let error = transfer_mmap_period(
            512,
            &stop,
            || Ok(240),
            || {
                stop.store(true, Ordering::Release);
                Ok(false)
            },
            |_, _| panic!("a partial period must not be committed"),
        )
        .unwrap_err();
        assert_eq!(error.errno(), libc::EINTR);
    }

    #[test]
    #[cfg_attr(miri, ignore = "ALSA device syscalls are not supported by Miri")]
    fn duplex_start_and_restart_prime_playback_and_start_capture() {
        let mut driver = HwDriver::new_with_options(
            "null",
            Some("null"),
            48000,
            16,
            HwOptions {
                period_frames: 512,
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..2 {
            assert_eq!(driver.capture.state(), State::Running);
            assert_eq!(driver.playback.state(), State::Running);
            for _ in 0..8 {
                driver.run_cycle().unwrap();
            }
            driver.restart_duplex().unwrap();
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "ALSA device syscalls are not supported by Miri")]
    fn capture_transfers_and_restarts_in_both_access_modes() {
        for access in [Access::MMapInterleaved, Access::RWInterleaved] {
            let pcm = PCM::new("null", Direction::Capture, false).unwrap();
            let (channels, _, period) =
                configure_pcm_access(&pcm, 48000, 2, 64, 128, 16, access).unwrap();
            let io = pcm.io_i16().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let timeout_stop = stop.clone();
            let (finished, done) = std::sync::mpsc::channel();
            let watchdog = std::thread::spawn(move || {
                if done
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .is_err()
                {
                    timeout_stop.store(true, Ordering::Release);
                }
            });
            let mut buffer = vec![0i16; period * channels];
            for _ in 0..2 {
                for _ in 0..8 {
                    assert_eq!(
                        read_interleaved(
                            &pcm,
                            &io,
                            &mut buffer,
                            channels,
                            access == Access::MMapInterleaved,
                            &stop
                        )
                        .unwrap(),
                        period
                    );
                }
                assert_eq!(pcm.state(), State::Running);
                pcm.drop().unwrap();
                pcm.prepare().unwrap();
            }
            finished.send(()).unwrap();
            watchdog.join().unwrap();
        }
    }

    // ALSA's null PCM exercises access negotiation and mmap begin/commit
    // without requiring a sound card or emitting audio.
    #[test]
    #[cfg_attr(miri, ignore = "ALSA device syscalls are not supported by Miri")]
    fn playback_transfers_and_restarts_in_both_access_modes() {
        for access in [Access::MMapInterleaved, Access::RWInterleaved] {
            let pcm = PCM::new("null", Direction::Playback, false).unwrap();
            let (channels, _, period) =
                configure_pcm_access(&pcm, 48000, 2, 64, 128, 16, access).unwrap();
            let io = pcm.io_i16().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let timeout_stop = stop.clone();
            let (finished, done) = std::sync::mpsc::channel();
            let watchdog = std::thread::spawn(move || {
                if done
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .is_err()
                {
                    timeout_stop.store(true, Ordering::Release);
                }
            });
            let buffer = vec![0i16; period * channels];
            for _ in 0..2 {
                for _ in 0..8 {
                    assert_eq!(
                        write_interleaved(
                            &pcm,
                            &io,
                            &buffer,
                            channels,
                            access == Access::MMapInterleaved,
                            &stop
                        )
                        .unwrap(),
                        period
                    );
                }
                assert_eq!(pcm.state(), State::Running);
                pcm.drop().unwrap();
                pcm.prepare().unwrap();
            }
            stop.store(true, Ordering::Release);
            if access == Access::MMapInterleaved {
                assert_eq!(
                    write_interleaved(&pcm, &io, &buffer, channels, true, &stop)
                        .unwrap_err()
                        .errno(),
                    libc::EINTR
                );
            }
            finished.send(()).unwrap();
            watchdog.join().unwrap();
        }
    }
}

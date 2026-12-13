use super::*;

#[cfg_attr(
    all(miri, any(target_os = "freebsd", target_os = "macos")),
    ignore = "Tokio runtime uses kqueue, which Miri does not support on FreeBSD or macOS"
)]
#[cfg_attr(
    all(miri, target_os = "windows"),
    ignore = "Tokio runtime uses Windows IOCP, which Miri does not support"
)]
#[tokio::test]
async fn process_node_job_sums_arena_buffers() {
    use crate::render_plan::{Op, RenderPlan};
    use std::cell::UnsafeCell;
    use std::collections::HashMap;

    let (_rx_unused_tx, rx_unused) = channel(1);
    let (tx, mut out_rx) = channel(8);
    let worker = Worker {
        id: 4,
        rx: rx_unused,
        tx,
        realtime_priority: 0,
    };
    let mut collector = basedrop::Collector::new();
    let plan = RenderPlan {
        buffer_size: 4,
        buffers: (0..3).map(|_| UnsafeCell::new(vec![0.0; 4])).collect(),
        buffer_latencies: (0..3)
            .map(|_| std::sync::atomic::AtomicUsize::new(0))
            .collect(),
        nodes: vec![Op::Sum {
            inputs: vec![0, 1],
            delays: vec![
                UnsafeCell::new(crate::render_plan::DelayLine::new()),
                UnsafeCell::new(crate::render_plan::DelayLine::new()),
            ],
            output: 2,
        }],
        indegree: vec![0],
        dependents: vec![vec![]],
        sources: vec![0],
        hw_in_map: vec![],
        hw_out_map: vec![],
        port_map: HashMap::new(),
        midi_edges: vec![],
        forced: vec![],
    };
    // Safety: test thread, no node is executing yet.
    unsafe {
        (&mut *plan.buffer_ptr(0)).copy_from_slice(&[0.25, 0.5, 0.75, 1.0]);
        (&mut *plan.buffer_ptr(1)).copy_from_slice(&[0.75, 0.5, 0.25, f32::NAN]);
    }
    let shared = std::sync::Arc::new(basedrop::Owned::new(&collector.handle(), plan));

    worker
        .process_node_job(crate::executor::NodeJob {
            epoch: 1,
            plan: shared.clone(),
            node: 0,
        })
        .await;

    // Safety: the job completed, so the Sum node's writes are done.
    // The NaN in the second source is sanitized to 0 before adding.
    unsafe {
        assert_eq!(
            &*shared.buffer_ptr(2),
            &vec![1.0, 1.0, 1.0, 1.0],
            "sanitized sum in the arena"
        );
    }
    match out_rx.recv().await.expect("message") {
        Message::NodeDone {
            worker_id,
            epoch,
            node,
            ..
        } => {
            assert_eq!(worker_id, 4);
            assert_eq!(epoch, 1);
            assert_eq!(node, 0);
        }
        other => panic!("unexpected message: {other:?}"),
    }
    drop(shared);
    collector.collect();
    assert!(collector.try_cleanup().is_ok());
}

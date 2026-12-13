use super::*;

use std::cell::UnsafeCell;

fn dirty_delay_line() -> DelayLine {
    let mut line = DelayLine::new();
    line.reset(3);
    line.buffer.fill(1.0);
    line.pos = 2;
    line
}

#[test]
fn clear_processing_buffers_zeroes_arena_and_routing_delay_lines() {
    let plan = RenderPlan {
        buffer_size: 4,
        buffers: vec![UnsafeCell::new(vec![1.0; 4]), UnsafeCell::new(vec![2.0; 4])],
        buffer_latencies: vec![AtomicUsize::new(0), AtomicUsize::new(0)],
        nodes: vec![Op::Sum {
            inputs: vec![0],
            delays: vec![UnsafeCell::new(dirty_delay_line())],
            output: 1,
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
    plan.clear_processing_buffers();
    for buffer in &plan.buffers {
        // Safety: test-only, no node is executing.
        assert!(unsafe { &*buffer.get() }.iter().all(|&s| s == 0.0));
    }
    let Op::Sum { delays, .. } = &plan.nodes[0] else {
        panic!("expected Sum node");
    };
    let line = unsafe { &*delays[0].get() };
    assert!(line.buffer.iter().all(|&s| s == 0.0));
    assert_eq!(line.pos, 0);
}

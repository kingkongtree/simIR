// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Read-only bridge from the existing typed `ir::event::Event` observer stream to
//! [`TraceRecord`] projections.
//!
//! Future streaming collectors, headless query exporters, and GUI/MCP backends can wrap
//! their own bounded sink in [`RecordSink`] without changing `hart`/`machine` semantics or
//! the closed `ir::event::Event` enum. The callback receives one projected record at a
//! time; dropping or sampling remains the caller's policy and never alters execution.

use ir::event::{Event, EventSink};

use crate::schema::TraceRecord;

/// Event-sink adapter that projects each observation event into a [`TraceRecord`].
pub struct RecordSink<F> {
    callback: F,
}

impl<F: FnMut(TraceRecord)> RecordSink<F> {
    pub fn new(callback: F) -> Self {
        Self { callback }
    }

    pub fn into_inner(self) -> F {
        self.callback
    }
}

impl<F: FnMut(TraceRecord)> EventSink for RecordSink<F> {
    fn on_event(&mut self, event: Event) {
        (self.callback)(TraceRecord::from_event(&event));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir::event::{AccessEvent, AccessKind, DomainTag, MemoryAttrs};
    use isa::Privilege;

    #[test]
    fn projects_events_in_order_without_mutating_them() {
        let event = Event::Access(AccessEvent {
            seq: 3,
            pc: 0x1000,
            kind: AccessKind::Fetch,
            addr: 0x1000,
            width: 4,
            value: Some(0x0000_0013),
            attrs: MemoryAttrs::ram(),
            domain: DomainTag::hart(Privilege::Machine),
        });
        let mut seen = Vec::new();
        {
            let mut sink = RecordSink::new(|record: TraceRecord| seen.push(record));
            sink.on_event(event.clone());
        }
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0], TraceRecord::from_event(&event));
        assert_eq!(seen[0].seq, 3);
        assert_eq!(seen[0].pc, 0x1000);
    }
}

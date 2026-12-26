//! Opt-in Window and surface observations using actual authenticated SDK acks.
//! No raw protocol object ID or extra compositor operation is exposed.
use super::{Graph, Kind, Outcome, Ownership, ResourceId};
use crate::{
    time::Duration,
    window::{DamageRect, Frame, PixelFormat, PointerMode, SurfaceBatch, SurfaceEvent,
        SurfacePhase, Window, WindowEvent},
    Result,
};

impl Graph {
    pub fn open_window(&self, width: u32, height: u32) -> Result<TrackedWindow<'_>> {
        Window::open(width, height).map(|window| self.track_window(window))
    }
    pub fn open_window_format(&self, width: u32, height: u32, format: PixelFormat) -> Result<TrackedWindow<'_>> {
        Window::open_format(width, height, format).map(|window| self.track_window(window))
    }
    pub fn open_window_legacy(&self, width: u32, height: u32) -> Result<TrackedWindow<'_>> {
        Window::open_legacy(width, height).map(|window| self.track_window(window))
    }
    /// Observe an existing uniquely owned session, without opening another one.
    /// Its last acknowledged surface stage is known, not a liveness assertion.
    pub fn track_window(&self, mut window: Window) -> TrackedWindow<'_> {
        let id = self.register(Kind::Window, None);
        self.update(id, None, Some(Outcome::WindowOpenAcknowledged));
        let phase = window.begin_surface_observation();
        let surface = SurfaceObservation::begin(self, id, phase);
        TrackedWindow { graph: self, id, window: Some(window), surface }
    }
    /// Number of surface transition events lost by a bounded internal ledger.
    /// Distinct from Snapshot::missed (omitted resource registrations).
    pub fn missed_surface_events(&self) -> u64 {
        self.state.borrow().lost_surface_events
    }
    fn lost_surface_events(&self, count: u64) {
        let mut state = self.state.borrow_mut();
        state.lost_surface_events = state.lost_surface_events.saturating_add(count);
    }
}

struct SurfaceObservation {
    current: Option<ResourceId>,
}
impl SurfaceObservation {
    fn begin(graph: &Graph, parent: Option<ResourceId>, phase: SurfacePhase) -> Self {
        let mut surface = Self { current: None };
        surface.start(graph, parent, phase);
        surface
    }
    fn start(&mut self, graph: &Graph, parent: Option<ResourceId>, phase: SurfacePhase) {
        let outcome = match phase {
            SurfacePhase::Absent => return,
            SurfacePhase::Created => Outcome::SurfaceCreateAcknowledged,
            SurfacePhase::Configured => Outcome::SurfaceConfigureAcknowledged,
        };
        self.current = graph.register(Kind::Surface, parent);
        graph.update(self.current, None, Some(outcome));
    }
    fn finish(&mut self, graph: &Graph, ownership: Ownership, outcome: Option<Outcome>) {
        graph.update(self.current.take(), Some(ownership), outcome);
    }
    fn observe(&mut self, graph: &Graph, parent: Option<ResourceId>, batch: SurfaceBatch) {
        for event in batch.events() {
            match event {
                SurfaceEvent::Created => {
                    // A fresh creation without a preceding observed destroy is
                    // not evidence that the earlier surface was retired.
                    if self.current.is_some() {
                        self.finish(graph, Ownership::ObservationLost, None);
                        graph.lost_surface_events(1);
                    }
                    self.start(graph, parent, SurfacePhase::Created);
                }
                SurfaceEvent::Configured => {
                    graph.update(self.current, None, Some(Outcome::SurfaceConfigureAcknowledged));
                }
                SurfaceEvent::Destroyed => {
                    self.finish(graph, Ownership::Consumed, Some(Outcome::SurfaceDestroyAcknowledged));
                }
            }
        }
        if batch.lost != 0 {
            // Prefix is valid; the suffix is unknown. End the old observation
            // without a fake destroy, then start a new local observation of the
            // SDK's actual latest acknowledged phase if present.
            self.finish(graph, Ownership::ObservationLost, None);
            graph.lost_surface_events(batch.lost);
            self.start(graph, parent, batch.phase);
        }
    }
}

/// Owns the existing one-session, single-thread native Window. A new surface
/// after a confirmed DestroySurface receives a fresh local observation ID.
/// No graph registration is needed for drawing, receiving or cleanup to work.
pub struct TrackedWindow<'g> {
    graph: &'g Graph,
    id: Option<ResourceId>,
    window: Option<Window>,
    surface: SurfaceObservation,
}
impl TrackedWindow<'_> {
    pub fn id(&self) -> Option<ResourceId> { self.id }
    pub fn surface_id(&self) -> Option<ResourceId> { self.surface.current }
    fn window(&self) -> &Window { self.window.as_ref().unwrap() }
    fn window_mut(&mut self) -> &mut Window { self.window.as_mut().unwrap() }
    fn drain(&mut self) {
        let batch = self.window_mut().drain_surface_observation();
        self.surface.observe(self.graph, self.id, batch);
    }
    pub fn size(&self) -> (u32, u32) { self.window().size() }
    pub fn draw(&mut self, paint: impl FnMut(&mut Frame<'_>)) -> Result<()> {
        let result = self.window_mut().draw(paint);
        self.drain();
        result
    }
    pub fn try_draw(&mut self, paint: impl FnMut(&mut Frame<'_>) -> Result<()>) -> Result<()> {
        let result = self.window_mut().try_draw(paint);
        self.drain();
        result
    }
    pub fn try_draw_damage(&mut self, paint: impl FnMut(&mut Frame<'_>) -> Result<Option<DamageRect>>) -> Result<()> {
        let result = self.window_mut().try_draw_damage(paint);
        self.drain();
        result
    }
    pub fn next_event(&mut self, timeout: Duration) -> Result<Option<WindowEvent>> {
        let result = self.window_mut().next_event(timeout);
        self.drain();
        result
    }
    pub fn supports_pointer_mode(&self) -> bool { self.window().supports_pointer_mode() }
    pub fn pointer_mode(&self) -> PointerMode { self.window().pointer_mode() }
    pub fn request_pointer_mode(&mut self, mode: PointerMode) -> Result<u32> { self.window_mut().request_pointer_mode(mode) }
    pub fn launch_id(&self) -> u32 { self.window().launch_id() }
    pub fn enable_metrics(&mut self, enabled: bool) { self.window_mut().enable_metrics(enabled); }
    pub fn reset_metrics(&mut self) { self.window_mut().reset_metrics(); }
    pub fn metrics(&self) -> crate::ui::WindowMetrics { self.window().metrics() }
    pub fn input_lifecycle(&self) -> bool { self.window().input_lifecycle() }
    pub fn reload_desktop(&mut self) -> Result<()> { self.window_mut().reload_desktop() }
    pub fn notify(&mut self, text: &str) -> Result<()> { self.window_mut().notify(text) }
    /// Existing transfer pump, neither a graph attachment nor new authority.
    pub fn transfers(&mut self) -> Result<&mut crate::transfer::Client> { self.window_mut().transfers() }

    /// Existing native Disconnect exchange. Distinguish session acknowledgement
    /// from a separate DestroySurface acknowledgement and from scanout.
    pub fn close(mut self) -> Result<()> {
        self.drain();
        let result = self.window.take().unwrap().close();
        match result {
            Ok(()) => {
                self.surface.finish(self.graph, Ownership::Consumed, Some(Outcome::SurfaceDisconnectAcknowledged));
                self.graph.update(self.id, Some(Ownership::Consumed), Some(Outcome::WindowDisconnectAcknowledged));
            }
            Err(error) => {
                self.surface.finish(self.graph, Ownership::WrapperDropped, None);
                self.graph.update(self.id, Some(Ownership::Consumed), Some(Outcome::CloseFailed(error)));
            }
        }
        result
    }
    /// End both local observations and return the same Window/session.
    pub fn into_inner(mut self) -> Window {
        self.drain();
        self.window_mut().end_surface_observation();
        self.surface.finish(self.graph, Ownership::HandedOff, None);
        self.graph.update(self.id, Some(Ownership::HandedOff), None);
        self.window.take().unwrap()
    }
}
impl Drop for TrackedWindow<'_> {
    fn drop(&mut self) {
        if self.window.is_some() {
            self.drain();
            // Window's existing nonblocking best-effort disconnect runs with
            // no graph borrow. Do not invent a remote acknowledgement.
            drop(self.window.take().unwrap());
            self.surface.finish(self.graph, Ownership::WrapperDropped, None);
            self.graph.update(self.id, Some(Ownership::WrapperDropped), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::Observation;
    use crate::window::resource_observation::SurfaceTrace;

    fn find(graph: &Graph, id: ResourceId) -> Observation {
        graph.snapshot().unwrap().observations.into_iter().find(|entry| entry.id == id).unwrap()
    }
    #[test]
    fn actual_ack_sequence_retires_old_local_id_and_creates_new_one() {
        let graph = Graph::try_new(4).unwrap();
        let window = graph.register(Kind::Window, None).unwrap();
        let mut trace = SurfaceTrace::new();
        trace.acknowledged(SurfaceEvent::Created);
        trace.acknowledged(SurfaceEvent::Configured);
        let mut surface = SurfaceObservation::begin(&graph, Some(window), trace.begin());
        let original = surface.current.unwrap();
        assert_eq!(find(&graph, original).outcome, Outcome::SurfaceConfigureAcknowledged);
        assert_eq!(find(&graph, original).derived_from, Some(window));
        // Model the exact RESULT barriers in Window::recreate_surface. No
        // native compositor operation is claimed by this host-only test.
        for event in [SurfaceEvent::Destroyed, SurfaceEvent::Created, SurfaceEvent::Configured] {
            trace.acknowledged(event);
        }
        surface.observe(&graph, Some(window), trace.drain());
        let replacement = surface.current.unwrap();
        assert_ne!(original, replacement);
        assert_eq!(find(&graph, original).ownership, Ownership::Consumed);
        assert_eq!(find(&graph, original).outcome, Outcome::SurfaceDestroyAcknowledged);
        assert_eq!(find(&graph, replacement).ownership, Ownership::Held);
        assert_eq!(find(&graph, replacement).outcome, Outcome::SurfaceConfigureAcknowledged);
        assert_eq!(graph.missed_surface_events(), 0);
        surface.finish(&graph, Ownership::WrapperDropped, None);
        assert_eq!(find(&graph, replacement).outcome, Outcome::SurfaceConfigureAcknowledged);
        assert_eq!(find(&graph, window).ownership, Ownership::Held);
    }
    #[test]
    fn overflow_and_capacity_do_not_fake_retirement_or_authority() {
        let graph = Graph::try_new(2).unwrap();
        let window = graph.register(Kind::Window, None).unwrap();
        let mut trace = SurfaceTrace::new();
        trace.acknowledged(SurfaceEvent::Created);
        trace.acknowledged(SurfaceEvent::Configured);
        let mut surface = SurfaceObservation::begin(&graph, Some(window), trace.begin());
        let original = surface.current.unwrap();
        for _ in 0..128 { trace.acknowledged(SurfaceEvent::Configured); }
        // Last known stage remains configured but the omitted transition is
        // explicitly a gap. A full graph cannot register the resync.
        surface.observe(&graph, Some(window), trace.drain());
        assert_eq!(find(&graph, original).ownership, Ownership::ObservationLost);
        assert_eq!(find(&graph, original).outcome, Outcome::SurfaceConfigureAcknowledged);
        assert_eq!(surface.current, None);
        assert!(graph.missed_surface_events() > 0);
        assert_eq!(graph.snapshot().unwrap().missed, 1);
        assert!(graph.discard_retired(original));
        trace.acknowledged(SurfaceEvent::Destroyed);
        trace.acknowledged(SurfaceEvent::Created);
        surface.observe(&graph, Some(window), trace.drain());
        let replacement = surface.current.unwrap();
        assert_ne!(original, replacement);
        assert_eq!(find(&graph, replacement).outcome, Outcome::SurfaceCreateAcknowledged);
    }
}

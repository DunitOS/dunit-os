//! Real desktop Window graph observation, including the existing stale-paint
//! recovery path and explicit compositor disconnect. No new protocol fixture.
#![no_std]
#![no_main]
use dunit::{
    errno, resources::{Graph, Kind, Observation, Outcome, Ownership, ResourceId},
    time::{self, Duration}, window::{Frame, WindowEvent, IN_KEY}, Error, Result,
};

fn find(graph: &Graph, id: ResourceId) -> Result<Observation> {
    graph.snapshot()?.observations.into_iter().find(|entry| entry.id == id).ok_or(Error(errno::EIO))
}
fn paint(frame: &mut Frame<'_>) {
    let (width, height) = frame.size();
    let pixels = frame.pixels_mut();
    pixels.fill(0xff183646);
    // Distinct real shader-free client pixels for the native screenshot.
    for y in 0..height as usize {
        let x = width as usize / 4;
        let end = (x + width as usize / 2).min(width as usize);
        pixels[y * width as usize + x..y * width as usize + end].fill(0xff4bb998);
    }
}

#[dunit::main]
fn main() -> Result<()> {
    let graph = Graph::try_new(16)?;
    assert_eq!(graph.open_window(0, 320).err(), Some(Error(errno::EINVAL)));
    assert!(graph.snapshot()?.observations.is_empty());
    let mut window = graph.open_window(480, 320)?;
    let session = window.id().ok_or(Error(errno::EIO))?;
    let opened = window.surface_id().ok_or(Error(errno::EIO))?;
    assert_eq!(find(&graph, session)?.kind, Kind::Window);
    assert_eq!(find(&graph, session)?.outcome, Outcome::WindowOpenAcknowledged);
    assert_eq!(find(&graph, opened)?.kind, Kind::Surface);
    assert_eq!(find(&graph, opened)?.derived_from, Some(session));
    assert_eq!(find(&graph, opened)?.outcome, Outcome::SurfaceConfigureAcknowledged);
    assert!(!graph.discard_retired(opened));
    window.draw(paint)?;
    let original = window.surface_id().ok_or(Error(errno::EIO))?;
    let initial = window.size();
    assert_eq!(find(&graph, original)?.outcome, Outcome::SurfaceConfigureAcknowledged);
    dunit::println!("[GRAPHWIN] opened and real first frame ready")?;
    let mut recovered = false;
    let mut restored = false;
    loop {
        match window.next_event(Duration::from_secs(60))? {
            Some(WindowEvent::Input(input)) if !recovered && input.kind == IN_KEY && input.value == b'a' as u32 => {
                let mut calls = 0;
                window.try_draw(|frame| {
                    calls += 1;
                    if calls == 1 {
                        // QMP sends the existing maximize shortcut while this
                        // real private frame is being painted, making COMMIT stale.
                        // A graph snapshot inside paint must not borrow a locked graph.
                        assert_eq!(find(&graph, original)?.ownership, Ownership::Held);
                        dunit::println!("[GRAPHWIN] painting stale-configure probe")?;
                        time::sleep(Duration::from_secs(2))?;
                    }
                    paint(frame);
                    Ok(())
                })?;
                assert!(calls >= 2, "stale frame was not repainted");
                assert_ne!(window.size(), initial);
                let replacement = window.surface_id().ok_or(Error(errno::EIO))?;
                assert_ne!(original, replacement);
                let retired = find(&graph, original)?;
                assert_eq!(retired.ownership, Ownership::Consumed);
                assert_eq!(retired.outcome, Outcome::SurfaceDestroyAcknowledged);
                let now = find(&graph, replacement)?;
                assert_eq!(now.ownership, Ownership::Held);
                assert_eq!(now.outcome, Outcome::SurfaceConfigureAcknowledged);
                assert_eq!(now.derived_from, Some(session));
                assert_eq!(window.id(), Some(session));
                assert!(graph.discard_retired(original));
                assert_eq!(graph.missed_surface_events(), 0);
                recovered = true;
                dunit::println!("[GRAPHWIN] actual DestroySurface ack retired old observation; replacement configured and repainted")?;
            }
            Some(WindowEvent::Resized { .. }) => {
                window.draw(paint)?;
                let current = window.surface_id().ok_or(Error(errno::EIO))?;
                assert_eq!(find(&graph, current)?.outcome, Outcome::SurfaceConfigureAcknowledged);
                if recovered && window.size() == initial && !restored {
                    restored = true;
                    dunit::println!("[GRAPHWIN] actual restored geometry and frame ready")?;
                }
            }
            Some(WindowEvent::CloseRequested) => break,
            _ => {}
        }
    }
    assert!(recovered && restored);
    let last = window.surface_id().ok_or(Error(errno::EIO))?;
    assert!(!graph.discard_retired(last));
    window.close()?;
    assert_eq!(find(&graph, session)?.ownership, Ownership::Consumed);
    assert_eq!(find(&graph, session)?.outcome, Outcome::WindowDisconnectAcknowledged);
    assert_eq!(find(&graph, last)?.ownership, Ownership::Consumed);
    assert_eq!(find(&graph, last)?.outcome, Outcome::SurfaceDisconnectAcknowledged);
    assert_eq!(graph.snapshot()?.missed, 0);
    assert_eq!(graph.missed_surface_events(), 0);
    dunit::println!("[GRAPHWIN] explicit Disconnect ack; session and current surface consumed; no fictitious destroy")?;
    Ok(())
}

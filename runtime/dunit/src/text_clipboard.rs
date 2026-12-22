//! Shared asynchronous text defaults for controlled widgets and custom native
//! editors. The adapter supplies a context snapshot and validates it when applying
//! the single replacement; this module never edits a model while receiving IPC.
use crate::{Error, Result};
use alloc::collections::BTreeMap;
use dunit_transfer::{Action, Client, Event, Format, Kind, Offer, Payload, Status};
/// Password/disabled fields must return no export; read-only fields may export
/// a selection but cannot accept Cut/Paste.
pub trait Context {
    fn selected_text(&self) -> Option<&str>;
    fn writable(&self) -> bool;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Copy,
    Cut,
    Paste,
}
impl Command {
    pub fn from_scancode(scan: i32) -> Option<Self> {
        match scan {
            0x2e => Some(Self::Copy),
            0x2d => Some(Self::Cut),
            0x2f => Some(Self::Paste),
            _ => None,
        }
    }
}
/// Keyboard defaults shared by custom native editors. Clipboard commands are
/// dispatched separately, after application event cancellation.
pub fn edit_command(
    input: &crate::window::Input,
    multiline: bool,
) -> Option<crate::ui::EditCommand> {
    use crate::ui::EditCommand::*;
    let modifiers = input.y as u8;
    if modifiers & !(libdunit::KEYMOD_CTRL | libdunit::KEYMOD_SHIFT) != 0 {
        return None;
    }
    let word = modifiers & libdunit::KEYMOD_CTRL != 0;
    let extend = modifiers & libdunit::KEYMOD_SHIFT != 0;
    match input.x {
        0x4b => Some(Left { extend, word }),
        0x4d => Some(Right { extend, word }),
        0x47 if word && multiline => Some(DocumentHome { extend }),
        0x4f if word && multiline => Some(DocumentEnd { extend }),
        0x47 => Some(Home { extend }),
        0x4f => Some(End { extend }),
        0x48 if multiline => Some(Up { extend }),
        0x50 if multiline => Some(Down { extend }),
        0x0e => Some(Backspace { word }),
        0x53 => Some(Delete { word }),
        0x1e if word => Some(SelectAll),
        0x2c if word && extend => Some(Redo),
        0x2c if word => Some(Undo),
        0x15 if word => Some(Redo),
        _ if !word => char::from_u32(input.value).and_then(|c| {
            if multiline && matches!(c, '\n' | '\r') {
                Some(Insert('\n'))
            } else if !c.is_control() {
                Some(Insert(c))
            } else {
                None
            }
        }),
        _ => None,
    }
}
pub fn preferences() -> Offer {
    Offer {
        formats: alloc::vec![Format::Text],
        actions: 1,
        preferred: Action::Copy,
    }
}
// One active snapshot plus at most the rest of the transfer client's 128
// pending reads. Old snapshots are dropped; only their identities survive.
const MAX_SUPERSEDED_PASTES: usize = 127;

pub struct Session<C> {
    cut: Option<(u64, C)>,
    paste: Option<(u64, Option<u64>, C)>,
    superseded: BTreeMap<u64, Option<u64>>,
}
impl<C> Default for Session<C> {
    fn default() -> Self {
        Self {
            cut: None,
            paste: None,
            superseded: BTreeMap::new(),
        }
    }
}
fn native(error: dunit_transfer::Error) -> Error {
    Error(error.0)
}
impl<C: Context> Session<C> {
    fn remember_read(&mut self, request: u64, context: C) {
        if let Some((old_request, old_transfer, _)) = self.paste.replace((request, None, context)) {
            self.superseded.insert(old_request, old_transfer);
        }
    }

    pub fn command(&mut self, client: &mut Client, command: Command, context: C) -> Result<()> {
        match command {
            Command::Copy | Command::Cut => {
                if command == Command::Cut && !context.writable() {
                    return Ok(());
                }
                if let Some(text) = context.selected_text() {
                    let request = client
                        .publish_clipboard(Payload::text(text).map_err(native)?, 1, Action::Copy)
                        .map_err(native)?;
                    self.cut = if command == Command::Cut {
                        Some((request, context))
                    } else {
                        None
                    };
                }
            }
            Command::Paste => {
                if context.writable() {
                    if self.paste.is_some() && self.superseded.len() >= MAX_SUPERSEDED_PASTES {
                        return Err(Error(libdunit::ENOBUFS));
                    }
                    let request = client.read_clipboard(preferences()).map_err(native)?;
                    self.remember_read(request, context);
                }
            }
        }
        Ok(())
    }
    /// `apply` checks the current model/focus against the saved context and
    /// performs one atomic replacement. False means stale/rejected, with no edit.
    /// Returns whether an accepted edit needs painting.
    pub fn event(
        &mut self,
        client: &mut Client,
        event: &Event,
        apply: impl FnMut(&C, &str) -> Result<bool>,
    ) -> Result<bool> {
        self.event_with_completion(event, apply, |transfer, status| {
            client
                .complete(transfer, status)
                .map(|_| ())
                .map_err(native)
        })
    }

    fn event_with_completion(
        &mut self,
        event: &Event,
        mut apply: impl FnMut(&C, &str) -> Result<bool>,
        mut complete: impl FnMut(u64, Status) -> Result<()>,
    ) -> Result<bool> {
        let m = event.message;
        match m.kind {
            Kind::Result => {
                if self.cut.as_ref().is_some_and(|(r, _)| *r == m.request) {
                    let (_, context) = self.cut.take().unwrap();
                    if m.arg0 == Status::Ok as u32 {
                        return apply(&context, "");
                    }
                }
                if m.arg0 != Status::Ok as u32 {
                    self.superseded.remove(&m.request);
                    if self.paste.as_ref().is_some_and(|(r, _, _)| *r == m.request) {
                        self.paste = None;
                    }
                }
            }
            Kind::Offer => {
                if let Some(id) = self.superseded.get_mut(&m.request) {
                    *id = Some(m.transfer);
                }
                if let Some((request, id, _)) = &mut self.paste {
                    if *request == m.request {
                        *id = Some(m.transfer);
                    }
                }
            }
            Kind::Data => {
                // The client has drained and validated this payload. Completing
                // it now releases the broker's live read without racing Data.
                if self.superseded.get(&m.request) == Some(&Some(m.transfer)) {
                    self.superseded.remove(&m.request);
                    complete(m.transfer, Status::Cancelled)?;
                    return Ok(false);
                }
                if self
                    .paste
                    .as_ref()
                    .is_some_and(|(r, id, _)| *r == m.request && *id == Some(m.transfer))
                {
                    let (_, _, context) = self.paste.take().unwrap();
                    let changed =
                        if let Some(text) = event.payload.as_ref().and_then(|p| p.text_value()) {
                            apply(&context, text)
                        } else {
                            Ok(false)
                        };
                    let status = match changed {
                        Ok(true) => Status::Ok,
                        Ok(false) => Status::Cancelled,
                        Err(_) => Status::Failed,
                    };
                    let completed = complete(m.transfer, status);
                    let changed = changed?;
                    completed?;
                    return Ok(changed);
                }
            }
            Kind::Cancelled | Kind::Finished => {
                self.superseded.retain(|_, id| *id != Some(m.transfer));
                if event.source && self.cut.as_ref().is_some_and(|(r, _)| *r == m.request) {
                    self.cut = None;
                }
                if self
                    .paste
                    .as_ref()
                    .is_some_and(|(_, id, _)| *id == Some(m.transfer))
                {
                    self.paste = None;
                }
            }
            _ => {}
        }
        Ok(false)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Snapshot(u64);
    impl Context for Snapshot {
        fn selected_text(&self) -> Option<&str> {
            Some("selection")
        }
        fn writable(&self) -> bool {
            true
        }
    }
    fn event(kind: Kind, request: u64, id: u64, source: bool, payload: Option<Payload>) -> Event {
        Event {
            message: dunit_transfer::Message {
                kind,
                request,
                transfer: id,
                arg0: 0,
                arg1: 0,
            },
            offer: None,
            payload,
            source,
        }
    }
    #[test]
    fn superseded_clipboard_data_still_attempts_completion() {
        let mut session = Session::default();
        // The native Client creates a shared handle to submit an Offer. Record
        // the two resulting IDs without invoking a native syscall on the host.
        session.remember_read(1, Snapshot(1));
        session.remember_read(2, Snapshot(2));
        let mut completion_unavailable = Client::new(1, 0);
        session
            .event(
                &mut completion_unavailable,
                &event(Kind::Offer, 1, 41, false, None),
                |_, _| panic!("offer must not edit"),
            )
            .unwrap();
        let result = session.event(
            &mut completion_unavailable,
            &event(Kind::Data, 1, 41, false, Some(Payload::text("old").unwrap())),
            |_, _| panic!("superseded paste must not edit"),
        );
        assert_eq!(result, Err(Error(libdunit::EOPNOTSUPP)));
    }

    #[test]
    fn broker_retires_superseded_reads_and_latest_context_edits_once() {
        use dunit_transfer::{
            broker::{Body, Broker, Effect},
            Message,
        };
        let msg = |kind, request, transfer, arg0| Message {
            kind,
            request,
            transfer,
            arg0,
            arg1: 0,
        };
        let mut broker = Broker::new(1_000);
        broker.connect(1);
        broker.connect(2);
        broker.focus(Some(1));
        let publish = broker.request(
            1,
            msg(Kind::ClipboardOffer, 1, 0, 0),
            Some(Body::Offer(preferences())),
            0,
            false,
        );
        let source_id = match publish.as_slice() {
            [Effect::Send { message, .. }] if message.kind == Kind::RequestData => message.transfer,
            other => panic!("expected data request: {other:?}"),
        };
        let text = "я👩‍💻whole";
        broker.request(
            1,
            msg(Kind::ProvideData, 2, source_id, 0),
            Some(Body::Data(Payload::text(text).unwrap().bundle)),
            1,
            false,
        );
        broker.focus(Some(2));
        let mut session = Session::default();
        let mut reads = alloc::vec![];
        for request in 1..=2 {
            session.remember_read(request, Snapshot(request));
            for packet in broker.request(
                2,
                msg(Kind::ClipboardRead, request, 0, 0),
                Some(Body::Offer(preferences())),
                2,
                false,
            ) {
                let Effect::Send { to: 2, message, body: Some(body), .. } = packet else {
                    panic!("expected authorized clipboard delivery");
                };
                let (offer, payload) = match body {
                    Body::Offer(offer) => (Some(offer), None),
                    Body::Data(bundle) => {
                        assert_eq!(broker.custody(message.transfer), Some(source_id));
                        (None, Some(Payload::new(bundle, alloc::vec![]).unwrap()))
                    }
                    _ => panic!("unexpected clipboard body"),
                };
                reads.push(Event { message, offer, payload, source: false });
            }
        }
        assert_eq!(reads.len(), 4);
        let mut completion_request = 2;
        let mut completions = alloc::vec![];
        let mut changes = 0;
        for incoming in &reads {
            session
                .event_with_completion(
                    incoming,
                    |context, actual| {
                        assert_eq!(context.0, 2);
                        assert_eq!(actual, text);
                        changes += 1;
                        Ok(true)
                    },
                    |id, status| {
                        completion_request += 1;
                        let reply = broker.request(
                            2,
                            msg(Kind::Complete, completion_request, id, status as u32),
                            None,
                            3,
                            false,
                        );
                        assert!(reply.iter().any(|effect| matches!(
                            effect, Effect::Send { message, .. }
                            if message.kind == Kind::Finished
                                && message.transfer == id && message.arg0 == status as u32
                        )));
                        assert_eq!(broker.custody(id), None);
                        completions.push((id, status));
                        Ok(())
                    },
                )
                .unwrap();
        }
        assert_eq!(changes, 1);
        assert_eq!(
            completions,
            [
                (reads[0].message.transfer, Status::Cancelled),
                (reads[2].message.transfer, Status::Ok),
            ]
        );
        assert!(session.superseded.is_empty());
        assert!(session.paste.is_none());
    }

    #[test]
    fn superseded_matching_is_bounded_and_does_not_consume_foreign_data() {
        let mut session = Session::default();
        session.remember_read(1, Snapshot(1));
        session.paste.as_mut().unwrap().1 = Some(41);
        session.remember_read(2, Snapshot(2));
        let mut client = Client::new(1, 0);
        for incoming in [
            event(Kind::Data, 9, 41, false, Some(Payload::text("other").unwrap())),
            event(Kind::Data, 1, 99, false, Some(Payload::text("other").unwrap())),
            event(Kind::Cancelled, 1, 99, false, None),
        ] {
            assert_eq!(
                session.event(&mut client, &incoming, |_, _| panic!("unrelated edit")),
                Ok(false)
            );
        }
        assert_eq!(session.superseded.get(&1), Some(&Some(41)));
        session
            .event(
                &mut client,
                &event(Kind::Cancelled, 9, 41, false, None),
                |_, _| panic!("cancelled edit"),
            )
            .unwrap();
        assert!(session.superseded.is_empty());

        let newest = MAX_SUPERSEDED_PASTES as u64 + 2;
        for request in 3..=newest {
            session.remember_read(request, Snapshot(request));
        }
        assert_eq!(session.superseded.len(), MAX_SUPERSEDED_PASTES);
        assert_eq!(
            session.command(&mut client, Command::Paste, Snapshot(0)),
            Err(Error(libdunit::ENOBUFS))
        );
        let mut denied = event(Kind::Result, 2, 0, false, None);
        denied.message.arg0 = Status::Denied as u32;
        session
            .event(&mut client, &denied, |_, _| panic!("denied edit"))
            .unwrap();
        assert_eq!(session.superseded.len(), MAX_SUPERSEDED_PASTES - 1);
        assert_eq!(
            session.command(&mut client, Command::Paste, Snapshot(0)),
            Err(Error(libdunit::EOPNOTSUPP))
        );
        assert!(matches!(session.paste, Some((_, _, Snapshot(id))) if id == newest));
    }

    #[test]
    fn an_application_error_still_completes_the_read_and_preserves_the_error() {
        let mut session = Session::default();
        session.remember_read(1, Snapshot(3));
        session.paste.as_mut().unwrap().1 = Some(41);
        let mut calls = 0;
        let data = event(Kind::Data, 1, 41, false, Some(Payload::text("whole").unwrap()));
        let result = session.event_with_completion(
            &data,
            |_, _| Err(Error(libdunit::EINVAL)),
            |id, status| {
                assert_eq!((id, status), (41, Status::Failed));
                calls += 1;
                Err(Error(libdunit::ENOBUFS))
            },
        );
        assert_eq!(result, Err(Error(libdunit::EINVAL)));
        assert_eq!(calls, 1);
        assert!(session.paste.is_none());
    }

    #[test]
    fn completion_uses_transfer_identity_and_applies_the_whole_payload_once() {
        let mut session = Session {
            cut: None,
            paste: Some((7, Some(21), Snapshot(3))),
            ..Session::default()
        };
        let mut client = Client::new(1, gui_protocol_v1::wire::FEATURE_DATA_TRANSFER);
        let mut calls = 0;
        session
            .event(
                &mut client,
                &event(Kind::Cancelled, 7, 101, false, None),
                |_, _| panic!("unrelated cancel"),
            )
            .unwrap();
        assert!(session.paste.is_some());
        let data = event(
            Kind::Data,
            7,
            21,
            false,
            Some(Payload::text("я👩‍💻\\nwhole").unwrap()),
        );
        assert!(session
            .event(&mut client, &data, |context, text| {
                calls += 1;
                assert_eq!(context.0, 3);
                assert_eq!(text, "я👩‍💻\\nwhole");
                Ok(true)
            })
            .unwrap());
        assert_eq!(calls, 1);
        assert!(session.paste.is_none());
    }
    #[test]
    fn cut_waits_for_durable_ack_and_rejected_stale_paste_never_creates_a_prefix() {
        let mut session = Session {
            cut: Some((4, Snapshot(5))),
            paste: Some((7, Some(21), Snapshot(3))),
            ..Session::default()
        };
        let mut client = Client::new(1, gui_protocol_v1::wire::FEATURE_DATA_TRANSFER);
        session
            .event(
                &mut client,
                &event(Kind::Cancelled, 4, 100, false, None),
                |_, _| panic!("foreign cancellation"),
            )
            .unwrap();
        assert!(session.cut.is_some());
        assert!(session
            .event(
                &mut client,
                &event(Kind::Result, 4, 11, true, None),
                |context, text| {
                    assert_eq!(context.0, 5);
                    assert_eq!(text, "");
                    Ok(true)
                }
            )
            .unwrap());
        let data = event(
            Kind::Data,
            7,
            21,
            false,
            Some(Payload::text("whole").unwrap()),
        );
        assert!(!session.event(&mut client, &data, |_, _| Ok(false)).unwrap());
        assert!(session.paste.is_none());
    }
}

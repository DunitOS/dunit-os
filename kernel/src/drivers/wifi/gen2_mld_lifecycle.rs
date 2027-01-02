//! Host-qualified private MLD context lifecycle over the real Gen2 Session.
//!
//! Serializers are tied to the exact pinned firmware/MAC/PHY/link/peer plans.
//! A command ACK advances only that firmware resource's bookkeeping; it is
//! never an AP association, an RF authorization, an open port or an IP link.
//! Not registered in the physical boot path: active regulatory permission,
//! SF/power/session-protection, data DMA and the station-service bridge still
//! need separate native qualification before a live caller may use this.

use super::{
    alive::Packet,
    command::CommandId,
    firmware_init::{self, Session, Step},
    mld_link::{self, BeaconTiming},
    mld_mac::{self, AssociationId},
    mld_sta::{self, PeerPlan},
    mpdu,
    phy,
    registers::Registers,
    tx_complete::{self, Ledger, Observation, Retired},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Stage {
    Fresh,
    Preparing,
    ContextsAcknowledged,
    UpdatingAssociation,
    AssociationContextsAcknowledged,
    Removing,
    Removed,
    StopRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Action {
    MacAdd,
    LinkAdd,
    PhyAdd,
    RlcConfigure,
    LinkBind,
    LinkActivate,
    PeerAdd,
    PeerAssociated,
    LinkTiming,
    MacAssociatedPendingPort,
    MacDisassociate,
    PeerRemove,
    LinkDeactivate,
    LinkRemove,
    PhyRemove,
    MacRemove,
}

impl Action {
    fn command(self) -> CommandId {
        match self {
            Self::MacAdd | Self::MacAssociatedPendingPort | Self::MacDisassociate | Self::MacRemove =>
                mld_mac::MAC_CONFIG,
            Self::LinkAdd | Self::LinkBind | Self::LinkActivate | Self::LinkTiming |
            Self::LinkDeactivate | Self::LinkRemove => mld_link::LINK_CONFIG,
            Self::PhyAdd | Self::PhyRemove => phy::PHY_CONTEXT,
            Self::RlcConfigure => phy::RLC_CONFIG,
            Self::PeerAdd | Self::PeerAssociated => mld_sta::STA_CONFIG,
            Self::PeerRemove => mld_sta::STA_REMOVE,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Event {
    Idle,
    Progress,
    Submitted(Action),
    Acknowledged(Action),
    OtherNotification,
    RxDiscarded,
    /// Normalized, unprotected MPDU only. Not Ethernet or controlled-port data.
    Rx { bytes: usize, channel: u8, signal_dbm: Option<i16> },
    TxRetired(Retired),
}

#[derive(Debug)]
pub(super) enum Error {
    Session(firmware_init::Error),
    InvalidTransition,
    PendingCommand,
    UnexpectedReply,
    UnexpectedReplyPayload(usize),
    UnmatchedContextReply,
    MismatchedAssociation,
    NoTxQueue,
    TxPending,
    InvalidTxQueue,
    TxQueueNeedsStop,
    UnexpectedTxCompletion,
    Tx(tx_complete::Error),
    StopRequired,
}

/// Must originate from the existing accepted-association station logic and
/// a matching beacon. The coordinator checks identity, not Wi-Fi policy.
#[derive(Clone, Copy)]
pub(super) struct AssociationObservation {
    pub(super) bssid: [u8; 6],
    pub(super) channel: u8,
    pub(super) aid: AssociationId,
    pub(super) timing: BeaconTiming,
}

#[derive(Default)]
struct Acknowledged {
    mac: bool,
    link: bool,
    phy: bool,
    rlc: bool,
    bound: bool,
    active: bool,
    peer: bool,
    peer_associated: bool,
    timing: bool,
    mac_associated: bool,
}

impl Acknowledged {
    fn any(&self) -> bool {
        self.mac || self.link || self.phy || self.rlc || self.bound ||
            self.active || self.peer || self.peer_associated || self.timing || self.mac_associated
    }

    fn next_setup(&self) -> Option<Action> {
        if !self.mac { Some(Action::MacAdd) }
        else if !self.link { Some(Action::LinkAdd) }
        else if !self.phy { Some(Action::PhyAdd) }
        else if !self.rlc { Some(Action::RlcConfigure) }
        else if !self.bound { Some(Action::LinkBind) }
        else if !self.active { Some(Action::LinkActivate) }
        else if !self.peer { Some(Action::PeerAdd) }
        else { None }
    }

    fn next_association(&self) -> Option<Action> {
        if !self.peer_associated { Some(Action::PeerAssociated) }
        else if !self.timing { Some(Action::LinkTiming) }
        else if !self.mac_associated { Some(Action::MacAssociatedPendingPort) }
        else { None }
    }

    fn next_removal(&self) -> Option<Action> {
        if self.mac_associated { Some(Action::MacDisassociate) }
        else if self.peer { Some(Action::PeerRemove) }
        else if self.active { Some(Action::LinkDeactivate) }
        else if self.link { Some(Action::LinkRemove) }
        else if self.phy { Some(Action::PhyRemove) }
        else if self.mac { Some(Action::MacRemove) }
        else { None }
    }

    fn observe_ack(&mut self, action: Action) {
        match action {
            Action::MacAdd => self.mac = true,
            Action::LinkAdd => self.link = true,
            Action::PhyAdd => self.phy = true,
            Action::RlcConfigure => self.rlc = true,
            Action::LinkBind => self.bound = true,
            Action::LinkActivate => self.active = true,
            Action::PeerAdd => self.peer = true,
            Action::PeerAssociated => self.peer_associated = true,
            Action::LinkTiming => self.timing = true,
            Action::MacAssociatedPendingPort => self.mac_associated = true,
            Action::MacDisassociate => self.mac_associated = false,
            Action::PeerRemove => {
                self.peer = false;
                self.peer_associated = false;
            }
            Action::LinkDeactivate => self.active = false,
            Action::LinkRemove => {
                self.link = false;
                self.bound = false;
                self.timing = false;
            }
            Action::PhyRemove => {
                self.phy = false;
                self.rlc = false; // reference sends no RLC after PHY removal
            }
            Action::MacRemove => self.mac = false,
        }
    }
}

/// Exclusive private Session owner for the known control-plane sequence.
/// Dropping with any owned or uncertain context, pending command, or
/// attached scheduler queue fences the session. It cannot silently return a
/// live firmware session to another caller with forgotten ownership.
pub(super) struct Owner<'s, 'dev, 'p, 'l, 'm, 'fw, R: Registers> {
    session: &'s mut Session<'dev, R>,
    peer: &'p PeerPlan<'l, 'm, 'fw>,
    stage: Stage,
    acknowledged: Acknowledged,
    pending: Option<Action>,
    association: Option<AssociationObservation>,
    tx: Option<Ledger>,
}

impl<'s, 'dev, 'p, 'l, 'm, 'fw, R: Registers> Owner<'s, 'dev, 'p, 'l, 'm, 'fw, R> {
    /// This host-qualified worker is not called by native boot. Its future
    /// caller must prove current physical session identity, active regulatory
    /// permission and the unimplemented auxiliary firmware prerequisites.
    pub(super) fn new(
        session: &'s mut Session<'dev, R>,
        peer: &'p PeerPlan<'l, 'm, 'fw>,
    ) -> Result<Self, Error> {
        session.claim_context_owner().map_err(Error::Session)?;
        Ok(Self {
            session,
            peer,
            stage: Stage::Fresh,
            acknowledged: Acknowledged::default(),
            pending: None,
            association: None,
            tx: None,
        })
    }

    pub(super) fn stage(&self) -> Stage {
        self.stage
    }

    pub(super) fn pending_action(&self) -> Option<Action> {
        self.pending
    }

    /// Context ownership only. A false result never permits freeing the
    /// Session RX/command DMA: existing hardware quiescence remains mandatory.
    pub(super) fn requires_device_stop(&self) -> bool {
        self.stage == Stage::StopRequired || self.pending.is_some() ||
            self.acknowledged.any() || self.tx.is_some()
    }

    pub(super) fn begin_setup(&mut self) -> Result<(), Error> {
        self.ensure_healthy()?;
        if self.stage != Stage::Fresh || self.pending.is_some() {
            return Err(Error::InvalidTransition);
        }
        self.stage = Stage::Preparing;
        Ok(())
    }

    pub(super) fn begin_association_update(
        &mut self,
        accepted: AssociationObservation,
    ) -> Result<(), Error> {
        self.ensure_healthy()?;
        if self.stage != Stage::ContextsAcknowledged || self.pending.is_some() {
            return Err(Error::InvalidTransition);
        }
        if accepted.bssid != self.peer.identity().1 ||
            accepted.channel != self.peer.link_plan().phy_plan().identity().1
        {
            return Err(Error::MismatchedAssociation);
        }
        if self.tx.as_ref().is_some_and(|q| q.pinned_index().is_some()) {
            return Err(Error::TxPending);
        }
        self.association = Some(accepted);
        self.stage = Stage::UpdatingAssociation;
        Ok(())
    }

    /// Cancel or remove only at an acknowledged boundary, and only when no
    /// data scheduler queue is owned. Even a drained queue is still allocated:
    /// until its independent verified remove/stop protocol exists, require
    /// the device-stop/quiescence path rather than pretend it was released.
    pub(super) fn begin_removal(&mut self) -> Result<(), Error> {
        self.ensure_healthy()?;
        if self.pending.is_some() {
            return Err(Error::PendingCommand);
        }
        if self.stage == Stage::Removed || self.stage == Stage::Removing {
            return Err(Error::InvalidTransition);
        }
        if self.tx.is_some() {
            self.abandon();
            return Err(Error::TxQueueNeedsStop);
        }
        self.stage = if self.acknowledged.any() { Stage::Removing } else { Stage::Removed };
        Ok(())
    }

    /// Adopt only a newly allocated external queue's validated ledger.
    ///
    /// # Safety
    /// The future data-queue owner must already have correlated the exact
    /// SCD v3 ADD/v2 reply to this same live Session, own the unaliased queue
    /// and all pinned DMA backing, and exclude stale RX. It must retain the
    /// DMA through verified device stop. This is bookkeeping only; no such
    /// real queue allocator or publication path is provided by this module.
    pub(super) unsafe fn attach_owned_tx_ledger(
        &mut self,
        ledger: Ledger,
    ) -> Result<(), (Error, Ledger)> {
        if let Err(error) = self.ensure_healthy() {
            return Err((error, ledger));
        }
        if !matches!(self.stage, Stage::ContextsAcknowledged | Stage::AssociationContextsAcknowledged) ||
            self.pending.is_some() || self.tx.is_some() || !ledger.ready_for_adoption()
        {
            return Err((Error::InvalidTxQueue, ledger));
        }
        self.tx = Some(ledger);
        Ok(())
    }

    /// Reserve a single logical descriptor before a later separately
    /// implemented publisher. This does not write or publish anything.
    pub(super) fn reserve_tx_slot(&mut self) -> Result<u8, Error> {
        self.ensure_healthy()?;
        if !matches!(self.stage, Stage::ContextsAcknowledged | Stage::AssociationContextsAcknowledged) ||
            self.pending.is_some()
        {
            return Err(Error::InvalidTransition);
        }
        let result = self.tx.as_mut().ok_or(Error::NoTxQueue)?.reserve_for_publication();
        match result {
            Ok(slot) => Ok(slot),
            Err(error) => {
                if error != tx_complete::Error::Busy {
                    self.abandon();
                }
                Err(Error::Tx(error))
            }
        }
    }

    pub(super) fn pinned_tx_slot(&self) -> Option<u8> {
        self.tx.as_ref().and_then(Ledger::pinned_index)
    }

    /// A failed publication, timeout, malformed matching reply or explicit
    /// cancellation of an indeterminate operation must fence the session and
    /// retain all uncertain ownership until externally verified device stop.
    pub(super) fn abandon(&mut self) {
        self.stage = Stage::StopRequired;
        self.session.fence_unresolved_operation();
        if let Some(tx) = &mut self.tx {
            tx.poison();
        }
    }

    /// One actual Session worker step. The worker's original deadline and
    /// command correlation are authoritative. Never reset a pending deadline.
    pub(super) fn poll(&mut self, rx_out: &mut [u8]) -> Result<Event, Error> {
        self.ensure_healthy()?;
        if self.pending.is_none() {
            if let Some(action) = self.next_action() {
                self.pending = Some(action);
                if let Err(error) = self.submit(action) {
                    self.abandon();
                    return Err(error);
                }
                return Ok(Event::Submitted(action));
            }
        }

        let step = match self.session.step() {
            Ok(step) => step,
            Err(error) => {
                self.abandon();
                return Err(Error::Session(error));
            }
        };
        match step {
            Step::Idle => Ok(Event::Idle),
            Step::Progress => Ok(Event::Progress),
            Step::WaitExpired => {
                self.abandon();
                Err(Error::UnexpectedReply)
            }
            Step::Reply { command, packet } => {
                let Some(action) = self.pending else {
                    self.abandon();
                    return Err(Error::UnexpectedReply);
                };
                if command != action.command() {
                    self.abandon();
                    return Err(Error::UnexpectedReply);
                }
                // The selected commands use the reference driver's normal
                // no-status command ACK. A nonempty unexpected response is
                // not interpreted as success; silicon shape remains a gate.
                if packet.payload_len != 0 {
                    self.abandon();
                    return Err(Error::UnexpectedReplyPayload(packet.payload_len));
                }

                self.pending = None;
                self.acknowledged.observe_ack(action);
                self.finish_if_complete();
                Ok(Event::Acknowledged(action))
            }
            Step::Notification(packet) => self.observe_notification(packet, rx_out),
        }
    }

    fn ensure_healthy(&self) -> Result<(), Error> {
        if self.stage == Stage::StopRequired { Err(Error::StopRequired) } else { Ok(()) }
    }

    fn next_action(&self) -> Option<Action> {
        match self.stage {
            Stage::Preparing => self.acknowledged.next_setup(),
            Stage::UpdatingAssociation => self.acknowledged.next_association(),
            Stage::Removing => self.acknowledged.next_removal(),
            _ => None,
        }
    }

    fn finish_if_complete(&mut self) {
        if self.next_action().is_some() { return; }
        self.stage = match self.stage {
            Stage::Preparing => Stage::ContextsAcknowledged,
            Stage::UpdatingAssociation => Stage::AssociationContextsAcknowledged,
            Stage::Removing => Stage::Removed,
            stage => stage,
        };
        if self.stage == Stage::Removed { self.association = None; }
    }

    fn submit(&mut self, action: Action) -> Result<(), Error> {
        let link = self.peer.link_plan();
        let mac = link.mac_plan();
        let id = action.command();
        let submitted = match action {
            Action::MacAdd => self.session.submit_command(id, &mac.add_unassociated()),
            Action::LinkAdd => self.session.submit_command(id, &link.add_inactive()),
            Action::PhyAdd => self.session.submit_command(id, &link.phy_plan().setup().0),
            Action::RlcConfigure => self.session.submit_command(id, &link.phy_plan().setup().1),
            Action::LinkBind => self.session.submit_command(id, &link.bind_phy()),
            Action::LinkActivate => self.session.submit_command(id, &link.activate()),
            Action::PeerAdd => self.session.submit_command(id, &self.peer.configure_unassociated()),
            Action::PeerAssociated => self.session.submit_command(id,
                &self.peer.configure_associated(self.association.ok_or(Error::InvalidTransition)?.aid)),
            Action::LinkTiming => self.session.submit_command(id,
                &link.associated_timing(self.association.ok_or(Error::InvalidTransition)?.timing)),
            Action::MacAssociatedPendingPort => self.session.submit_command(id,
                &mac.modify_associated_pending_port(self.association.expect("association stage").aid)),
            Action::MacDisassociate => self.session.submit_command(id, &mac.modify_unassociated()),
            Action::PeerRemove => self.session.submit_command(id, &self.peer.removal()),
            Action::LinkDeactivate => self.session.submit_command(id, &link.deactivate()),
            Action::LinkRemove => self.session.submit_command(id, &link.removal()),
            Action::PhyRemove => self.session.submit_command(id, &link.phy_plan().removal()),
            Action::MacRemove => self.session.submit_command(id, &mac.removal()),
        };
        submitted.map_err(Error::Session)
    }

    fn observe_notification(&mut self, packet: Packet, rx_out: &mut [u8]) -> Result<Event, Error> {
        if (packet.group, packet.opcode) == (0, 0x1c) {
            let Some(tx) = &mut self.tx else {
                self.abandon();
                return Err(Error::UnexpectedTxCompletion);
            };
            let result = tx.observe(packet, self.session.payload(packet));
            match result {
                Ok(Observation::OtherPacket) => Ok(Event::OtherNotification),
                Ok(Observation::Retired(retired)) => Ok(Event::TxRetired(retired)),
                Err(error) => { self.abandon(); Err(Error::Tx(error)) }
            }
        } else if (packet.group, packet.opcode) == mpdu::MPDU_NOTIFICATION {
            Ok(self.normalize_rx(packet, rx_out))
        } else if is_unmatched_context_reply(packet) {
            self.abandon();
            Err(Error::UnmatchedContextReply)
        } else {
            Ok(Event::OtherNotification)
        }
    }

    fn normalize_rx(&self, packet: Packet, out: &mut [u8]) -> Event {
        if !matches!(self.stage, Stage::ContextsAcknowledged | Stage::AssociationContextsAcknowledged) {
            return Event::RxDiscarded;
        }
        let Ok(Some(frame)) = mpdu::decode_open_mpdu(self.session.payload(packet)) else {
            return Event::RxDiscarded;
        };
        let link = self.peer.link_plan();
        let local = link.identity().1;
        let bssid = self.peer.identity().1;
        if frame.channel != link.phy_plan().identity().1 ||
            frame.header[10..16] != bssid
        {
            return Event::RxDiscarded;
        }
        let receiver = &frame.header[4..10];
        let kind = frame.header[0];
        let is_data = kind & 0x0c == 0x08;
        if is_data {
            // No data MPDU is exposed before the association context ACKs.
            // User-level wifi-core must still enforce the controlled port.
            if self.stage != Stage::AssociationContextsAcknowledged ||
                (receiver != local && receiver[0] & 1 == 0)
            {
                return Event::RxDiscarded;
            }
        } else if frame.header[16..22] != bssid ||
            (receiver != local &&
             !(receiver == [0xff; 6] && matches!(kind,0x80|0x50|0xa0|0xc0)))
        {
            return Event::RxDiscarded;
        }

        let length = frame.header.len() + frame.body.len();
        let Some(target) = out.get_mut(..length) else {
            return Event::RxDiscarded;
        };
        let (header,body) = target.split_at_mut(frame.header.len());
        header.copy_from_slice(frame.header);
        body.copy_from_slice(frame.body);
        Event::Rx { bytes: length, channel: frame.channel, signal_dbm: frame.signal_dbm }
    }
}

impl<R: Registers> Drop for Owner<'_, '_, '_, '_, '_, '_, R> {
    fn drop(&mut self) {
        if self.requires_device_stop() {
            self.abandon();
        }
    }
}

/// The underlying Session already correlates exact command sequence/ID.
/// A context command response it reports as an unsolicited ordinary reply
/// is stale or unmatched; it cannot advance resource state.
fn is_unmatched_context_reply(packet: Packet) -> bool {
    if packet.sequence & 0x8000 != 0 { return false; }
    matches!((packet.group & !0x40, packet.opcode),
        (0|1|5,8)|(3,8|9|10|12)|(5,0x17))
}

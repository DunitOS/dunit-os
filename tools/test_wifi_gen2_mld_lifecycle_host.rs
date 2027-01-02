//! Drive MLD context ownership through the actual existing Session/RFH/TFH
//! host model. Firmware bytes are original; fake Card replies are explicitly
//! fixture inputs. No physical commands, association or data queue allocation.

use super::*;
use crate::{
    firmware,
    mld_lifecycle::{Action, AssociationObservation, Error as OwnerError, Event, Owner, Stage},
    mld_link::{BeaconTiming, LegacyOptions, LinkPlan},
    mld_mac::{AssociationId,ManagedMacPlan,NicAckCapability,PinnedApi77},
    mld_sta::PeerPlan,
    phy::{ContextKey,RxChains,SurveyPlan},
    scan,
    tx_complete::{Ledger,TxOutcome,Retired,Error as TxError},
};

const LOCAL:[u8;6]=[2,0x10,0x20,0x30,0x40,0x50];
const AP:[u8;6]=[0x10,0x20,0x30,0x40,0x50,0x60];
const IMAGES:[&str;4]=[
    "iwlwifi-cc-a0-77.ucode",
    "iwlwifi-Qu-b0-hr-b0-77.ucode",
    "iwlwifi-Qu-c0-hr-b0-77.ucode",
    "iwlwifi-QuZ-a0-hr-b0-77.ucode",
];
const SETUP:[Action;7]=[
    Action::MacAdd,Action::LinkAdd,Action::PhyAdd,Action::RlcConfigure,
    Action::LinkBind,Action::LinkActivate,Action::PeerAdd,
];
const ASSOC:[Action;3]=[
    Action::PeerAssociated,Action::LinkTiming,Action::MacAssociatedPendingPort,
];
const REMOVE:[Action;6]=[
    Action::MacDisassociate,Action::PeerRemove,Action::LinkDeactivate,
    Action::LinkRemove,Action::PhyRemove,Action::MacRemove,
];

fn image(name:&str)->Vec<u8> {
    let dir=std::path::PathBuf::from(std::env::var_os("DUNIT_TEST_MLD_LIFECYCLE_FIRMWARE_DIR").unwrap());
    std::fs::read(dir.join(name)).unwrap()
}

fn word(bytes:&mut[u8],at:usize,value:u32) {
    bytes[at..at+4].copy_from_slice(&value.to_le_bytes());
}

fn with_peer<T>(bytes:&[u8], run:impl FnOnce(&PeerPlan<'_,'_,'_>)->T)->T {
    let pin=PinnedApi77::select(bytes).unwrap();
    let sections=firmware::gen2_sections(bytes,77).unwrap();
    let mac=ManagedMacPlan::new(pin,2,LOCAL,NicAckCapability::Unsupported).unwrap();
    // NVM/MCC are NOT actual observations of a laptop or active authorization.
    let mut factory=[0;nvm::MAX_INFO_BYTES];
    word(&mut factory,8,1); word(&mut factory,12,3);
    word(&mut factory,16,3); word(&mut factory,20,1);
    word(&mut factory,24,1); word(&mut factory,28+5*4,1);
    let factory=nvm::parse_info(&factory,true,true).unwrap();
    let mut mcc=[0;20+6*4];
    mcc[4..6].copy_from_slice(b"SU");
    word(&mut mcc,16,6); word(&mut mcc,20+5*4,1);
    let domain=scan::parse_domain(&factory,&mcc).unwrap();
    let phy=SurveyPlan::new(&sections,&factory,&domain,
        ContextKey{id:1,color:0x9a},6,RxChains{idle:1,active:1}).unwrap();
    let link=LinkPlan::new(&mac,phy,3,&[0x8b,0x96,0xb0,0x48],
        LegacyOptions{short_preamble:true,short_slot:true,erp_cts_protection:true}).unwrap();
    let peer=PeerPlan::new(&link,14,AP).unwrap();
    run(&peer)
}

fn wire_id(action:Action)->(u8,u8,u8) {
    match action {
        Action::MacAdd|Action::MacAssociatedPendingPort|Action::MacDisassociate|Action::MacRemove => (8,3,0),
        Action::LinkAdd|Action::LinkBind|Action::LinkActivate|Action::LinkTiming|
        Action::LinkDeactivate|Action::LinkRemove => (9,3,0),
        Action::PhyAdd|Action::PhyRemove => (8,1,0),
        Action::RlcConfigure => (8,5,2),
        Action::PeerAdd|Action::PeerAssociated => (10,3,0),
        Action::PeerRemove => (12,3,0),
    }
}
fn ack(index:usize,action:Action)->Frame<'static> {
    let (opcode,group,_)=wire_id(action);
    Frame::empty([opcode,group,index as u8,0])
}

fn scripts(actions:&[Action])->Vec<Vec<Frame<'static>>> {
    actions.iter().copied().enumerate().map(|(i,a)|vec![ack(i,a)]).collect()
}
fn as_replies<'a>(frames:&'a [Vec<Frame<'a>>])->Vec<Reply<'a>> {
    frames.iter().map(|batch|Reply::receive(batch)).collect()
}

fn accepted()->AssociationObservation {
    AssociationObservation {bssid:AP,channel:6,aid:AssociationId::new(2007).unwrap(),
        timing:BeaconTiming::new(100,3).unwrap()}
}

fn complete(owner:&mut Owner<'_,'_,'_,'_,'_,'_,Card<'_>>,actions:&[Action]) {
    let mut output=[0;256];
    for &action in actions {
        assert_eq!(owner.poll(&mut output).unwrap(),Event::Submitted(action));
        assert_eq!(owner.pending_action(),Some(action));
        assert!(owner.requires_device_stop());
        for attempt in 0..32 {
            match owner.poll(&mut output).unwrap() {
                Event::Acknowledged(actual) => {
                    assert_eq!(actual,action);
                    assert_eq!(owner.pending_action(),None);
                    break;
                }
                Event::Progress|Event::Idle|Event::OtherNotification => {
                    assert!(attempt<31,"no exact ACK");
                    assert_eq!(owner.pending_action(),Some(action));
                }
                other => panic!("unexpected fixture event {other:?}"),
            }
        }
    }
}

fn expected_body(peer:&PeerPlan<'_,'_,'_>,action:Action)->Vec<u8> {
    let link=peer.link_plan();
    let mac=link.mac_plan();
    match action {
        Action::MacAdd=>mac.add_unassociated().to_vec(),
        Action::LinkAdd=>link.add_inactive().to_vec(),
        Action::PhyAdd=>link.phy_plan().setup().0.to_vec(),
        Action::RlcConfigure=>link.phy_plan().setup().1.to_vec(),
        Action::LinkBind=>link.bind_phy().to_vec(),
        Action::LinkActivate=>link.activate().to_vec(),
        Action::PeerAdd=>peer.configure_unassociated().to_vec(),
        Action::PeerAssociated=>peer.configure_associated(accepted().aid).to_vec(),
        Action::LinkTiming=>link.associated_timing(accepted().timing).to_vec(),
        Action::MacAssociatedPendingPort=>mac.modify_associated_pending_port(accepted().aid).to_vec(),
        Action::MacDisassociate=>mac.modify_unassociated().to_vec(),
        Action::PeerRemove=>peer.removal().to_vec(),
        Action::LinkDeactivate=>link.deactivate().to_vec(),
        Action::LinkRemove=>link.removal().to_vec(),
        Action::PhyRemove=>link.phy_plan().removal().to_vec(),
        Action::MacRemove=>mac.removal().to_vec(),
    }
}

fn verify_wire(peer:&PeerPlan<'_,'_,'_>, actions:&[Action], commands:&[Vec<u8>]) {
    assert_eq!(commands.len(),actions.len());
    for (index,(&action,wire)) in actions.iter().zip(commands).enumerate() {
        let (op,group,version)=wire_id(action);
        let body=expected_body(peer,action);
        let [lo,hi]=(body.len() as u16).to_le_bytes();
        assert_eq!(wire[..8],[op,group,index as u8,0,lo,hi,0,version],"{action:?}");
        assert_eq!(&wire[8..],body,"{action:?}");
        if action==Action::LinkBind {
            // Linux requires an inactive, mask-0 PHY binding before activate.
            assert_eq!(wire[8..24],[2,0,0,0,3,0,0,0,2,0,0,0,1,0,0,0]);
            assert_eq!(wire[8+24..8+36],[0;12]);
        }
    }
}

#[test]
#[ignore = "requires four original official hash-pinned Intel images"]
fn all_exact_images_context_acks_and_reverse_removal_via_real_session() {
    for name in IMAGES {
        let bytes=image(name);
        with_peer(&bytes,|peer| {
            let actions=[&SETUP[..],&ASSOC[..],&REMOVE[..]].concat();
            let mut frames=scripts(&actions);
            // An unrelated asynchronous notification before the MAC ACK
            // cannot advance the command state.
            frames[0].insert(0,Frame::empty([0xee,0,0,0x80]));
            let replies=as_replies(&frames);
            let (_,commands)=with_session(&replies,0,|session| {
                {
                    let mut owner=Owner::new(session,peer).unwrap();
                    assert_eq!(owner.stage(),Stage::Fresh);
                    assert!(!owner.requires_device_stop());
                    assert!(matches!(owner.begin_association_update(accepted()),Err(OwnerError::InvalidTransition)));
                    owner.begin_setup().unwrap();
                    let mut out=[0;64];
                    assert_eq!(owner.poll(&mut out).unwrap(),Event::Submitted(Action::MacAdd));
                    assert_eq!(owner.pending_action(),Some(Action::MacAdd));
                    assert!(matches!(owner.begin_removal(),Err(OwnerError::PendingCommand)));
                    assert_eq!(owner.poll(&mut out).unwrap(),Event::OtherNotification);
                    assert_eq!(owner.pending_action(),Some(Action::MacAdd));
                    assert_eq!(owner.poll(&mut out).unwrap(),Event::Acknowledged(Action::MacAdd));
                    complete(&mut owner,&SETUP[1..]);
                    assert_eq!(owner.stage(),Stage::ContextsAcknowledged);

                    for wrong in [
                        AssociationObservation{bssid:[0x12,2,3,4,5,6],..accepted()},
                        AssociationObservation{channel:11,..accepted()},
                    ] {
                        assert!(matches!(owner.begin_association_update(wrong),Err(OwnerError::MismatchedAssociation)));
                        assert_eq!(owner.stage(),Stage::ContextsAcknowledged);
                    }
                    owner.begin_association_update(accepted()).unwrap();
                    complete(&mut owner,&ASSOC);
                    assert_eq!(owner.stage(),Stage::AssociationContextsAcknowledged);
                    assert!(owner.requires_device_stop());
                    owner.begin_removal().unwrap();
                    complete(&mut owner,&REMOVE);
                    assert_eq!(owner.stage(),Stage::Removed);
                    assert!(!owner.requires_device_stop());
                }
                // A fresh incarnation requires a new Session, even after
                // clean teardown; never reuse stale context sequence history.
                assert!(matches!(Owner::new(session,peer),
                    Err(OwnerError::Session(Error::ContextOwnerUsed))));
            });
            verify_wire(peer,&actions,&commands);
        });
        println!("{name}: actual Session correlated all 16 context commands, exact RLC header/bind order, reverse ACKed removal");
    }
}

#[test]
#[ignore = "requires original official hash-pinned Intel image"]
fn cancel_at_each_ack_boundary_removes_only_known_owned_resources() {
    let bytes=image(IMAGES[0]);
    with_peer(&bytes,|peer| {
        let cuts:&[&[Action]]=&[
            &[],
            &[Action::MacRemove],
            &[Action::LinkRemove,Action::MacRemove],
            &[Action::LinkRemove,Action::PhyRemove,Action::MacRemove],
            &[Action::LinkRemove,Action::PhyRemove,Action::MacRemove],
            &[Action::LinkRemove,Action::PhyRemove,Action::MacRemove],
            &[Action::LinkDeactivate,Action::LinkRemove,Action::PhyRemove,Action::MacRemove],
            &[Action::PeerRemove,Action::LinkDeactivate,Action::LinkRemove,Action::PhyRemove,Action::MacRemove],
        ];
        for (min,remove) in cuts.iter().enumerate() {
            let actions=[&SETUP[..min],remove].concat();
            let frames=scripts(&actions);
            let replies=as_replies(&frames);
            let (_,commands)=with_session(&replies,0,|session| {
                let mut owner=Owner::new(session,peer).unwrap();
                owner.begin_setup().unwrap();
                complete(&mut owner,&SETUP[..min]);
                owner.begin_removal().unwrap();
                complete(&mut owner,remove);
                assert_eq!(owner.stage(),Stage::Removed);
                assert!(!owner.requires_device_stop());
                // The zero-command cancellation still has the fixture's
                // initial ALIVE interrupt cause. Drain one actual idle
                // worker step, rather than weakening the Card cleanup gate.
                if min == 0 {
                    let mut out=[0;64];
                    assert!(matches!(owner.poll(&mut out).unwrap(),Event::Idle|Event::Progress));
                }
            });
            verify_wire(peer,&actions,&commands);
        }
    });
}

#[test]
#[ignore = "requires original official hash-pinned Intel image"]
fn unmatched_rejected_nonempty_timeout_and_fatal_replies_force_stop() {
    let bytes=image(IMAGES[0]);
    with_peer(&bytes,|peer| {
        // Exact wrong-sequence MAC reply, explicit failed flag, unexpected
        // reply body, no reply, and controller fatal before the matching ACK.
        for mode in 0..5 {
            let content=[1u8];
            let frames=match mode {
                0=>vec![Frame::empty([8,3,1,0])],
                1=>vec![Frame::empty([8,0x43,0,0])],
                2=>vec![Frame{header:[8,3,0,0],body:&content}],
                3=>vec![],
                4=>vec![Frame::empty([8,3,0,0])],
                _=>unreachable!(),
            };
            let replies=if mode==3 {vec![]} else {
                vec![Reply{frames:&frames,extra_cause:if mode==4 {INT_SW_ERROR}else{0}}]
            };
            let (_,commands)=with_session(&replies,if mode==3 {2_000_000}else{0},|session| {
                {
                    let mut owner=Owner::new(session,peer).unwrap();
                    owner.begin_setup().unwrap();
                    let mut output=[0;64];
                    assert_eq!(owner.poll(&mut output).unwrap(),Event::Submitted(Action::MacAdd));
                    let failed=owner.poll(&mut output).unwrap_err();
                    match mode {
                        0=>assert!(matches!(failed,OwnerError::UnmatchedContextReply)),
                        1=>assert!(matches!(failed,OwnerError::Session(Error::Command(_,command::Error::FirmwareRejected)))),
                        2=>assert!(matches!(failed,OwnerError::UnexpectedReplyPayload(1))),
                        3=>assert!(matches!(failed,OwnerError::Session(Error::CommandTimeout(_)))),
                        4=>assert!(matches!(failed,OwnerError::Session(Error::Registers(_)))),
                        _=>unreachable!(),
                    }
                    assert_eq!(owner.stage(),Stage::StopRequired);
                    assert_eq!(owner.pending_action(),Some(Action::MacAdd));
                    assert!(owner.requires_device_stop());
                    assert!(matches!(owner.begin_removal(),Err(OwnerError::StopRequired)));
                    assert!(matches!(owner.poll(&mut output),Err(OwnerError::StopRequired)));
                }
                assert!(matches!(session.submit_command(command::CommandId{opcode:1,group:1,version:0},&[]),
                    Err(Error::Poisoned)));
            });
            assert_eq!(commands.len(),1);
        }

        // Even a confirmed MAC ADD must not be forgotten when an owner
        // is dropped before acknowledged removal.
        let frames=scripts(&[Action::MacAdd]);
        let replies=as_replies(&frames);
        let (_,commands)=with_session(&replies,0,|session| {
            {
                let mut owner=Owner::new(session,peer).unwrap();
                owner.begin_setup().unwrap();
                complete(&mut owner,&[Action::MacAdd]);
            }
            assert!(matches!(session.submit_command(command::CommandId{opcode:1,group:1,version:0},&[]),
                Err(Error::Poisoned)));
        });
        assert_eq!(commands.len(),1);
    });
}

/// Raw RFH MPDU fixture; descriptor metadata and 802.11 header are explicit.
/// Padding and FCS are included so the real normalizer must remove them.
fn mpdu_payload(control:u16,channel:u8,receiver:[u8;6],transmitter:[u8;6],third:[u8;6],
                body:&[u8])->Vec<u8> {
    let length=24+2+body.len()+4;
    let mut p=vec![0;48+length];
    p[..2].copy_from_slice(&(length as u16).to_le_bytes());
    p[2]=0x20; p[3]=0x20|12; // FCS, pad, 24-byte header.
    word(&mut p,12,3); // CRC/FIFO OK.
    p[32..35].copy_from_slice(&[80,52,channel]);
    p[48..50].copy_from_slice(&control.to_le_bytes());
    p[52..58].copy_from_slice(&receiver);
    p[58..64].copy_from_slice(&transmitter);
    p[64..70].copy_from_slice(&third);
    p[72..74].fill(0xcc);
    p[74..74+body.len()].copy_from_slice(body);
    p[74+body.len()..].fill(0xdd);
    p
}

#[test]
#[ignore = "requires original official hash-pinned Intel image"]
fn real_rfh_packets_are_normalized_only_for_current_peer_and_acked_stage() {
    let bytes=image(IMAGES[0]);
    with_peer(&bytes,|peer| {
        let auth=mpdu_payload(0x00b0,6,LOCAL,AP,AP,&[0,0,2,0,0,0]);
        let wrong_peer=mpdu_payload(0x00b0,6,LOCAL,[0x12,1,2,3,4,5],AP,&[1]);
        let wrong_channel=mpdu_payload(0x00b0,11,LOCAL,AP,AP,&[1]);
        let protected=mpdu_payload(0x40b0,6,LOCAL,AP,AP,&[1]);
        let before_data=mpdu_payload(0x0208,6,LOCAL,AP,[0x12,2,3,4,5,6],&[1]);
        let eapol=[0xaa,0xaa,0x03,0,0,0,0x88,0x8e,1,2,3];
        let after_data=mpdu_payload(0x0208,6,LOCAL,AP,[0x12,2,3,4,5,6],&eapol);
        let actions=[&SETUP[..],&ASSOC[..]].concat();
        let mut frames:Vec<Vec<Frame<'_>>>=scripts(&actions);
        for body in [&auth[..],&wrong_peer,&wrong_channel,&protected,&before_data,&[0;47]] {
            frames[6].push(Frame{header:[0xc1,0,0,0x80],body});
        }
        frames[9].push(Frame{header:[0xc1,0,0,0x80],body:&after_data});
        let replies=as_replies(&frames);
        let (_,commands)=with_session(&replies,0,|session| {
            let mut owner=Owner::new(session,peer).unwrap();
            owner.begin_setup().unwrap();
            complete(&mut owner,&SETUP);
            let mut out=[0x5a;128];
            assert_eq!(owner.poll(&mut out).unwrap(),Event::Rx{bytes:30,channel:6,signal_dbm:Some(-52)});
            assert_eq!(&out[..24],&auth[48..72]);
            assert_eq!(&out[24..30],&[0,0,2,0,0,0]);
            assert_eq!(&out[30..],&[0x5a;98]);
            for _ in 0..5 {
                out.fill(0x5a);
                assert_eq!(owner.poll(&mut out).unwrap(),Event::RxDiscarded);
                assert_eq!(out,[0x5a;128]);
            }
            owner.begin_association_update(accepted()).unwrap();
            complete(&mut owner,&ASSOC);
            assert_eq!(owner.poll(&mut out).unwrap(),Event::Rx{bytes:35,channel:6,signal_dbm:Some(-52)});
            assert_eq!(&out[..24],&after_data[48..72]);
            assert_eq!(&out[24..35],&eapol);
            assert_eq!(owner.stage(),Stage::AssociationContextsAcknowledged);
            // This is a raw unprotected MPDU event, not an Ethernet/IP/port event.
            owner.abandon();
        });
        verify_wire(peer,&actions,&commands);
    });
}

fn tx_reply(queue:u16,next:u32,status:u16)->[u8;48] {
    let mut body=[0;48]; body[0]=1; body[3]=3;
    body[36..38].copy_from_slice(&queue.to_le_bytes());
    body[40..42].copy_from_slice(&status.to_le_bytes());
    word(&mut body,44,next);
    body
}

#[test]
#[ignore = "requires original official hash-pinned Intel image"]
fn matched_tx_completion_never_unlocks_teardown_of_an_owned_queue() {
    let bytes=image(IMAGES[0]);
    with_peer(&bytes,|peer| {
        let layout=firmware::gen2_sections(&bytes,77).unwrap().tx_layout_witness();
        // This is an explicit host-only synthetic ledger receipt, never a
        // claim of a native SCD allocation or published DMA.
        let synthetic_ledger=||Ledger::from_allocation_reply(layout,19,
            alive::Packet{opcode:0x17,group:5,sequence:19,payload_len:8},
            &[42,0,0,0,5,0,0,0]).unwrap();

        for incorrect in [false,true] {
            let other_queue=tx_reply(41,6,1);
            let completion=tx_reply(42,if incorrect{7}else{6},1);
            let mut frames:Vec<Vec<Frame<'_>>>=scripts(&SETUP);
            frames[6].push(Frame{header:[0x1c,0,4,0x80],body:&other_queue});
            frames[6].push(Frame{header:[0x1c,0,4,0x80],body:&completion});
            let replies=as_replies(&frames);
            let (_,commands)=with_session(&replies,0,|session| {
                {
                    let mut owner=Owner::new(session,peer).unwrap();
                    owner.begin_setup().unwrap();
                    complete(&mut owner,&SETUP);
                    // Sole mock ownership input; no scheduler command or DMA allocation.
                    unsafe { owner.attach_owned_tx_ledger(synthetic_ledger()) }.unwrap();
                    assert!(matches!(unsafe{owner.attach_owned_tx_ledger(synthetic_ledger())},
                        Err((OwnerError::InvalidTxQueue,_))));
                    assert_eq!(owner.reserve_tx_slot().unwrap(),5);
                    assert_eq!(owner.pinned_tx_slot(),Some(5));
                    assert!(matches!(owner.begin_association_update(accepted()),Err(OwnerError::TxPending)));
                    let mut output=[0;64];
                    assert_eq!(owner.poll(&mut output).unwrap(),Event::OtherNotification);
                    assert_eq!(owner.pinned_tx_slot(),Some(5));
                    if incorrect {
                        assert!(matches!(owner.poll(&mut output),
                            Err(OwnerError::Tx(TxError::UnexpectedSsn{expected:6,observed:7}))));
                        assert_eq!(owner.pinned_tx_slot(),Some(5));
                        assert_eq!(owner.stage(),Stage::StopRequired);
                    } else {
                        assert_eq!(owner.poll(&mut output).unwrap(),Event::TxRetired(Retired{
                            index:5,outcome:TxOutcome::Success,retries:3}));
                        assert_eq!(owner.pinned_tx_slot(),None);
                        // Descriptor completion is NOT proof scheduler queue is removed.
                        assert!(matches!(owner.begin_removal(),Err(OwnerError::TxQueueNeedsStop)));
                        assert_eq!(owner.stage(),Stage::StopRequired);
                    }
                    assert!(owner.requires_device_stop());
                }
                assert!(matches!(session.submit_command(command::CommandId{opcode:1,group:1,version:0},&[]),
                    Err(Error::Poisoned)));
            });
            verify_wire(peer,&SETUP,&commands);
        }
    });
}

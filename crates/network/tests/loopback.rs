//! End-to-end transport tests over real QUIC on 127.0.0.1.

// Test helpers outside `#[test]` fns are not covered by allow-unwrap-in-tests.
#![allow(clippy::unwrap_used)]

use std::net::{Ipv4Addr, SocketAddr};

use mf_network::{Endpoint, Identity, Mode, NetError, PairOutcome, PairingCandidate, Registry};
use mf_protocol::message::{ControlMessage, InputEvent, InputFrame, MotionDatagram};
use mf_protocol::{Epoch, HidUsage, Point, Seq};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

struct Node {
    id: Identity,
    ep: Endpoint,
    reg: Registry,
    name: &'static str,
}

fn node(name: &'static str) -> Node {
    let id = Identity::generate().unwrap();
    let ep = Endpoint::bind(&id, LOCALHOST).unwrap();
    Node {
        id,
        ep,
        reg: Registry::default(),
        name,
    }
}

fn pair_registries(a: &mut Node, b: &mut Node) {
    a.reg.add_paired(b.id.fingerprint(), b.name);
    b.reg.add_paired(a.id.fingerprint(), a.name);
}

/// Connect `a` → `b` in `mode`, returning both sides' results.
async fn connect(
    a: &Node,
    b: &Node,
    mode: Mode,
) -> (
    Result<mf_network::Session, NetError>,
    Result<mf_network::Session, NetError>,
) {
    let addr = b.ep.local_addr().unwrap();
    let server = async {
        let inc = b.ep.accept().await.unwrap();
        Endpoint::complete(inc, mode, b.name, &b.reg).await
    };
    let client = a.ep.connect(addr, mode, a.name, &a.reg);
    let (c, s) = tokio::join!(client, server);
    (c, s)
}

#[tokio::test]
async fn paired_peers_handshake_and_exchange_input() {
    let (mut a, mut b) = (node("controller"), node("receiver"));
    pair_registries(&mut a, &mut b);
    let (c, s) = connect(&a, &b, Mode::Normal).await;
    let (mut c, s) = (c.unwrap(), s.unwrap());

    assert_eq!(c.peer.fingerprint, b.id.fingerprint());
    assert_eq!(s.peer.fingerprint, a.id.fingerprint());
    assert_eq!(c.peer.name, "receiver");
    assert_eq!(s.peer.name, "controller");
    assert_eq!(c.peer.version, mf_protocol::version::CURRENT);

    // Control round trip.
    c.control
        .send(&ControlMessage::Heartbeat { sent_micros: 7 })
        .await
        .unwrap();
    let mut s = s;
    assert_eq!(
        s.control.recv().await.unwrap(),
        Some(ControlMessage::Heartbeat { sent_micros: 7 })
    );

    // Input stream preserves order.
    let mut tx = c.open_input().await.unwrap();
    let frames: Vec<InputFrame> = (1..=50)
        .map(|i| InputFrame {
            epoch: Epoch(1),
            seq: Seq(i),
            event: InputEvent::Key {
                usage: HidUsage(0x04 + (i % 20) as u16),
                pressed: i % 2 == 0,
            },
        })
        .collect();
    for f in &frames {
        tx.send(f).await.unwrap();
    }
    let mut rx = s.accept_input().await.unwrap();
    for f in &frames {
        assert_eq!(rx.recv().await.unwrap().as_ref(), Some(f));
    }

    // Motion datagrams arrive (loopback does not drop).
    let m = MotionDatagram {
        epoch: Epoch(1),
        seq: Seq(51),
        pos: Point::new(-1920, 540),
    };
    c.send_motion(&m).unwrap();
    assert_eq!(s.recv_motion().await.unwrap(), m);
    assert_eq!(s.bad_datagrams(), 0);

    // Clipboard items arrive whole, on their own stream, input untouched.
    let text = "naïve café — 🦀\n".repeat(20_000);
    c.send_clipboard_text(&text).await.unwrap();
    c.send_clipboard_text("second").await.unwrap();
    for want in [text.as_str(), "second"] {
        match s.accept_stream().await.unwrap() {
            mf_network::IncomingStream::Clipboard(item) => {
                assert_eq!(item.text().await.unwrap(), want);
            }
            other => panic!("expected clipboard, got {other:?}"),
        }
    }
    let too_big = "x".repeat(mf_network::transport::MAX_CLIPBOARD + 1);
    assert!(c.send_clipboard_text(&too_big).await.is_err());

    // Files: saved under a safe name, never overwriting, all bytes intact.
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src.bin");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let inbox = dir.path().join("inbox");
    std::fs::create_dir(&inbox).unwrap();
    std::fs::write(inbox.join("passwd"), b"existing").unwrap();
    let (sent, saved) = tokio::join!(c.send_file(&src, "../../etc/passwd"), async {
        let f = s.accept_file().await.unwrap();
        assert_eq!(f.name(), "../../etc/passwd");
        assert_eq!(f.size(), data.len() as u64);
        f.save_into(&inbox).await.unwrap()
    });
    assert_eq!(sent.unwrap(), data.len() as u64);
    assert_eq!(saved, inbox.join("passwd (1)"));
    assert_eq!(std::fs::read(&saved).unwrap(), data);
    assert_eq!(std::fs::read(inbox.join("passwd")).unwrap(), b"existing");
    // A refused file reports an error to the sender and leaves nothing.
    let (sent, ()) = tokio::join!(c.send_file(&src, "refused.bin"), async {
        s.accept_file().await.unwrap().refuse("too large").await;
    });
    let err = sent.unwrap_err().to_string();
    assert!(err.contains("refused the file: too large"), "{err}");
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 2);

    c.close().await;
    assert!(matches!(
        s.control.recv().await.unwrap(),
        Some(ControlMessage::Goodbye)
    ));
}

#[tokio::test]
async fn either_side_can_cancel_a_file_and_nothing_is_left_behind() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    let (mut a, mut b) = (node("sender"), node("receiver"));
    pair_registries(&mut a, &mut b);
    let (c, s) = connect(&a, &b, Mode::Normal).await;
    let (c, s) = (c.unwrap(), s.unwrap());
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.bin");
    std::fs::write(&src, vec![7u8; 64 * 1024 * 1024]).unwrap();
    let inbox = dir.path().join("inbox");

    let (got, stop) = (AtomicU64::new(0), AtomicBool::new(false));
    let (sent, saved) = tokio::join!(c.send_file(&src, "big.bin"), async {
        let f = s.accept_file().await.unwrap();
        let save = f.save_into_progress(&inbox, &got, &stop);
        let watch = async {
            while got.load(Ordering::Relaxed) == 0 {
                tokio::task::yield_now().await;
            }
            stop.store(true, Ordering::Relaxed);
        };
        tokio::join!(save, watch).0
    });
    assert!(matches!(saved, Err(NetError::Cancelled)), "{saved:?}");
    let err = sent.unwrap_err().to_string();
    assert!(err.contains("cancelled there"), "{err}");
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);

    let (done, stop) = (AtomicU64::new(0), AtomicBool::new(false));
    let send = c.send_file_progress(&src, "big.bin", &done, &stop);
    let watch = async {
        while done.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
        stop.store(true, Ordering::Relaxed);
    };
    let (sent, saved) = tokio::join!(async { tokio::join!(send, watch).0 }, async {
        s.accept_file().await.unwrap().save_into(&inbox).await
    });
    assert!(matches!(sent, Err(NetError::Cancelled)), "{sent:?}");
    assert!(saved.is_err());
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
}

#[tokio::test]
async fn malformed_datagrams_are_counted_and_skipped() {
    let (mut a, mut b) = (node("a"), node("b"));
    pair_registries(&mut a, &mut b);
    let (c, s) = connect(&a, &b, Mode::Normal).await;
    let (c, s) = (c.unwrap(), s.unwrap());
    c.connection()
        .send_datagram(bytes::Bytes::from_static(&[0xFF; 70]))
        .unwrap();
    c.connection()
        .send_datagram(bytes::Bytes::from_static(&[0xFF, 0xFF]))
        .unwrap();
    let good = MotionDatagram {
        epoch: Epoch(2),
        seq: Seq(1),
        pos: Point::new(0, 0),
    };
    c.send_motion(&good).unwrap();
    assert_eq!(s.recv_motion().await.unwrap(), good);
    assert_eq!(s.bad_datagrams(), 2);
}

#[tokio::test]
async fn unpaired_peer_is_refused_on_both_sides() {
    let (a, b) = (node("stranger"), node("receiver"));
    let (c, s) = connect(&a, &b, Mode::Normal).await;
    assert!(matches!(s, Err(NetError::Untrusted(fp)) if fp == a.id.fingerprint()));
    // The initiator also refuses (it does not trust b either) or sees b's refusal.
    assert!(matches!(
        c,
        Err(NetError::Untrusted(_) | NetError::RefusedByPeer)
    ));
}

#[tokio::test]
async fn one_sided_trust_is_refused() {
    // a trusts b, but b never paired with a.
    let (mut a, b) = (node("a"), node("b"));
    a.reg.add_paired(b.id.fingerprint(), "b");
    let (c, s) = connect(&a, &b, Mode::Normal).await;
    assert!(matches!(s, Err(NetError::Untrusted(_))));
    assert!(c.is_err(), "initiator must not get a usable session");
}

#[tokio::test]
async fn revoked_peer_is_refused() {
    let (mut a, mut b) = (node("a"), node("b"));
    pair_registries(&mut a, &mut b);
    b.reg.revoke(a.id.fingerprint());
    let (c, s) = connect(&a, &b, Mode::Normal).await;
    assert!(matches!(s, Err(NetError::Revoked(_))));
    assert!(c.is_err());
}

#[tokio::test]
async fn pairing_mode_and_session_mode_do_not_mix() {
    let (mut a, mut b) = (node("a"), node("b"));
    pair_registries(&mut a, &mut b);
    let addr = b.ep.local_addr().unwrap();
    let server = async {
        let inc = b.ep.accept().await.unwrap();
        Endpoint::complete(inc, Mode::Normal, b.name, &b.reg).await
    };
    let client = a.ep.connect(addr, Mode::Pairing, a.name, &a.reg);
    let (c, s) = tokio::join!(client, server);
    assert!(matches!(s, Err(NetError::WrongMode)));
    assert!(c.is_err());
}

async fn pair(
    a: &Node,
    b: &Node,
    accept_a: bool,
    accept_b: bool,
) -> (PairOutcome, PairOutcome, u32, u32) {
    let (c, s) = connect(a, b, Mode::Pairing).await;
    let ca = PairingCandidate::new(c.unwrap(), a.id.fingerprint()).unwrap();
    let cb = PairingCandidate::new(s.unwrap(), b.id.fingerprint()).unwrap();
    let (sa, sb) = (ca.code(), cb.code());
    assert_eq!(ca.peer_name(), "b");
    let (ra, rb) = tokio::join!(ca.finish(accept_a), cb.finish(accept_b));
    (ra.unwrap(), rb.unwrap(), sa, sb)
}

#[tokio::test]
async fn pairing_both_confirm_then_session_works() {
    let (mut a, mut b) = (node("a"), node("b"));
    let (ra, rb, sa, sb) = pair(&a, &b, true, true).await;
    assert_eq!(sa, sb, "both devices must show the same code");
    assert!(sa < 1_000_000);
    let PairOutcome::Paired {
        fingerprint: fa, ..
    } = ra
    else {
        panic!("{ra:?}")
    };
    let PairOutcome::Paired {
        fingerprint: fb,
        name,
    } = rb
    else {
        panic!("{rb:?}")
    };
    assert_eq!(fa, b.id.fingerprint());
    assert_eq!(fb, a.id.fingerprint());
    assert_eq!(name, "a");
    a.reg.add_paired(fa, "b");
    b.reg.add_paired(fb, "a");

    let (c, s) = connect(&a, &b, Mode::Normal).await;
    assert!(c.is_ok() && s.is_ok());
}

#[tokio::test]
async fn pairing_rejected_by_either_side_pairs_nobody() {
    let (a, b) = (node("a"), node("b"));
    let (ra, rb, _, _) = pair(&a, &b, true, false).await;
    assert_eq!(ra, PairOutcome::RejectedByPeer);
    assert_eq!(rb, PairOutcome::RejectedLocally);

    let (a, b) = (node("a"), node("b"));
    let (ra, rb, _, _) = pair(&a, &b, false, true).await;
    assert_eq!(ra, PairOutcome::RejectedLocally);
    assert_eq!(rb, PairOutcome::RejectedByPeer);
}

#[tokio::test]
async fn different_connections_give_different_codes() {
    // A MITM needs two handshakes; each has its own exporter secret, so the
    // codes differ (with probability 1 - 10^-6). Same pair, new connection:
    // the code changes too, so a code cannot be pre-computed.
    let (a, b) = (node("a"), node("b"));
    let (_, _, s1, _) = pair(&a, &b, false, false).await;
    let (_, _, s2, _) = pair(&a, &b, false, false).await;
    let (_, _, s3, _) = pair(&a, &b, false, false).await;
    assert!(s1 != s2 || s2 != s3, "codes repeated: {s1} {s2} {s3}");
}

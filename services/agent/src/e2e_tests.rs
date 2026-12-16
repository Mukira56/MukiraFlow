//! End-to-end tests: two complete agents in one process, talking real QUIC
//! over loopback, with a scripted capture backend and a recording injector.
//! Everything except the OS input APIs runs as in production: device
//! registry, dialling, session setup, the engine and both state machines.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mf_config::Paths;
use mf_input_core::Timings;
use mf_network::{Endpoint, Fingerprint, Registry};
use mf_platform::input::{CaptureEvent, Injector};
use mf_protocol::{HidUsage, MouseButton, Point, Rect, Side};
use tokio::sync::{mpsc, oneshot};

use crate::capture::CaptureCtl;
use crate::net::{self, Ctx};

type Log = Arc<Mutex<Vec<String>>>;

#[derive(Debug)]
struct RecordingInjector {
    log: Log,
    desktop: Rect,
}

impl RecordingInjector {
    fn push(&self, s: String) -> std::io::Result<()> {
        if let Ok(mut l) = self.log.lock() {
            l.push(s);
        }
        Ok(())
    }
}

impl Injector for RecordingInjector {
    fn desktop(&self) -> Rect {
        self.desktop
    }
    fn set_desktop(&mut self, rect: Rect) {
        self.desktop = rect;
    }
    fn move_to(&mut self, p: Point) -> std::io::Result<()> {
        self.push(format!("move {} {}", p.x, p.y))
    }
    fn button(&mut self, b: MouseButton, pressed: bool) -> std::io::Result<()> {
        self.push(format!("button {b:?} {pressed}"))
    }
    fn wheel(&mut self, dx: i32, dy: i32) -> std::io::Result<()> {
        self.push(format!("wheel {dx} {dy}"))
    }
    fn key(&mut self, u: HidUsage, pressed: bool) -> std::io::Result<()> {
        self.push(format!("key {:#x} {pressed}", u.0))
    }
}

/// A node whose identity and socket exist but whose agent is not running
/// yet, so registries can be prepared first.
struct Prepared {
    ctx: Ctx,
    ep: Endpoint,
    desktop: Rect,
    dir: tempfile::TempDir,
}

impl Prepared {
    fn new(name: &str, desktop: Rect) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = Paths {
            config_dir: dir.path().join("config"),
            data_dir: dir.path().join("data"),
        };
        let ctx = Ctx::load(paths, name).expect("ctx");
        let ep = net::bind_addr(&ctx, SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("bind");
        Self {
            ctx,
            ep,
            desktop,
            dir,
        }
    }

    fn fp(&self) -> Fingerprint {
        self.ctx.identity.fingerprint()
    }

    fn addr(&self) -> SocketAddr {
        self.ep.local_addr().expect("addr")
    }

    /// Trust `other`, optionally placing it and recording its address.
    fn trust(&self, other: &Prepared, side: Option<Side>, dial: bool) {
        let path = self.ctx.registry_path();
        let mut reg = Registry::load(&path).expect("registry");
        reg.add_paired(other.fp(), other.ctx.device_name.as_str());
        reg.set_side(other.fp(), side);
        if dial {
            reg.set_addr(other.fp(), &other.addr().to_string());
        }
        reg.save(&path).expect("save");
    }

    fn start(self) -> Node {
        self.launch(false).0
    }

    fn launch(self, late: bool) -> (Node, Option<(oneshot::Sender<CaptureCtl>, CaptureCtl)>) {
        let captured: Log = Arc::default();
        let injected: Log = Arc::default();
        let scripted = CaptureCtl::Scripted {
            desktop: self.desktop,
            log: captured.clone(),
        };
        let (capture, capture_later, handover) = if late {
            let (tx, rx) = oneshot::channel();
            (
                CaptureCtl::Unavailable(self.desktop),
                Some(rx),
                Some((tx, scripted)),
            )
        } else {
            (scripted, None, None)
        };
        let injector: Box<dyn Injector> = Box::new(RecordingInjector {
            log: injected.clone(),
            desktop: self.desktop,
        });
        let (cap_tx, cap_rx) = mpsc::channel(64);
        let (stop, stop_rx) = oneshot::channel::<()>();
        let ep = self.ep.clone();
        let task = tokio::spawn(net::serve(
            self.ctx,
            self.ep,
            crate::net::ServeOptions {
                capture_later,
                ..Default::default()
            },
            Timings::default(),
            capture,
            Some(injector),
            cap_rx,
            async {
                let _ = stop_rx.await;
            },
        ));
        let node = Node {
            cap: cap_tx,
            captured,
            injected,
            ep,
            stop: Some(stop),
            task,
            _dir: self.dir,
        };
        (node, handover)
    }
}

struct Node {
    cap: mpsc::Sender<CaptureEvent>,
    captured: Log,
    injected: Log,
    ep: Endpoint,
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Node {
    async fn capture(&self, ev: CaptureEvent) {
        self.cap.send(ev).await.expect("capture channel");
    }

    fn injected(&self) -> Vec<String> {
        self.injected.lock().map(|l| l.clone()).unwrap_or_default()
    }

    fn captured(&self) -> Vec<String> {
        self.captured.lock().map(|l| l.clone()).unwrap_or_default()
    }

    async fn stop(mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), &mut self.task).await;
    }
}

async fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for: {what}");
}

const WIN: Rect = Rect::new(0, 0, 1920, 1080);
const PARROT: Rect = Rect::new(0, 0, 1829, 1029);

/// Controller `a` (Windows-sized) with receiver `b` to its right.
async fn controller_and_receiver() -> (Node, Node) {
    let a = Prepared::new("controller", WIN);
    let b = Prepared::new("receiver", PARROT);
    a.trust(&b, Some(Side::Right), true);
    b.trust(&a, None, false);
    let (a, b) = (a.start(), b.start());
    // A learns B's screen, then arms its right edge.
    eventually("controller arms the right edge", || {
        a.captured().iter().any(|l| l == "sides right")
    })
    .await;
    (a, b)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edge_handoff_motion_keys_and_return() {
    let (a, b) = controller_and_receiver().await;

    // Pointer leaves A's right edge 540/1079 of the way down.
    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 540),
    })
    .await;
    // B places its cursor just inside its left edge at the same fraction.
    eventually("receiver places the entry point", || {
        b.injected().iter().any(|l| l.starts_with("move 2 "))
    })
    .await;
    let entry_y: i32 = b.injected()[0]
        .split(' ')
        .nth(2)
        .and_then(|v| v.parse().ok())
        .expect("entry y");
    assert!((514..=515).contains(&entry_y), "entry y {entry_y}");

    a.capture(CaptureEvent::Motion { dx: 100.0, dy: 0.0 }).await;
    eventually("motion is injected", || {
        b.injected().contains(&format!("move 102 {entry_y}"))
    })
    .await;

    for (usage, pressed) in [(0x04, true), (0x04, false)] {
        a.capture(CaptureEvent::Key {
            usage: HidUsage(usage),
            pressed,
        })
        .await;
    }
    a.capture(CaptureEvent::Button {
        button: MouseButton::Left,
        pressed: true,
    })
    .await;
    a.capture(CaptureEvent::Button {
        button: MouseButton::Left,
        pressed: false,
    })
    .await;
    a.capture(CaptureEvent::Wheel { dx: 0, dy: 120 }).await;
    eventually("keys, click and wheel are injected in order", || {
        let log = b.injected();
        let tail: Vec<&str> = log
            .iter()
            .map(String::as_str)
            .skip_while(|l| !l.starts_with("key"))
            .collect();
        tail == [
            "key 0x4 true",
            "key 0x4 false",
            &format!("move 102 {entry_y}"),
            "button Left true",
            &format!("move 102 {entry_y}"),
            "button Left false",
            "wheel 0 120",
        ]
    })
    .await;

    // Moving back across B's left edge returns control to A, which puts its
    // own cursor back just inside its right edge at the same height.
    a.capture(CaptureEvent::Motion {
        dx: -500.0,
        dy: 0.0,
    })
    .await;
    eventually("controller takes its pointer back", || {
        a.captured().iter().any(|l| l.starts_with("release 1917 "))
    })
    .await;
    let injected_before = b.injected().len();
    a.capture(CaptureEvent::Key {
        usage: HidUsage(0x05),
        pressed: true,
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        b.injected().len(),
        injected_before,
        "input after returning must stay local"
    );

    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn returned_pointer_does_not_bounce_back_across_the_edge() {
    let (a, b) = controller_and_receiver().await;
    let crossings = |n: &Node| {
        n.injected()
            .iter()
            .filter(|l| l.starts_with("move 2 "))
            .count()
    };

    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 540),
    })
    .await;
    eventually("first crossing", || crossings(&b) > 0).await;
    a.capture(CaptureEvent::Motion {
        dx: -500.0,
        dy: 0.0,
    })
    .await;
    eventually("pointer returns", || {
        a.captured().iter().any(|l| l.starts_with("release 1917 "))
    })
    .await;

    let releases = |n: &Node| {
        n.captured()
            .iter()
            .filter(|l| l.starts_with("release"))
            .count()
    };
    let before = releases(&a);
    let crossed = crossings(&b);
    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 540),
    })
    .await;
    eventually("an immediate re-touch is handed back locally", || {
        releases(&a) == before + 1
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        crossings(&b),
        crossed,
        "the pointer bounced back across the edge"
    );

    tokio::time::sleep(Duration::from_millis(700)).await;
    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 540),
    })
    .await;
    eventually("a deliberate crossing after the pause works", || {
        crossings(&b) > crossed
    })
    .await;

    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_serves_while_capture_is_still_starting() {
    let a = Prepared::new("controller", WIN);
    let b = Prepared::new("receiver", PARROT);
    a.trust(&b, Some(Side::Right), true);
    b.trust(&a, None, false);
    let (a, handover) = a.launch(true);
    let b = b.start();
    let (tx, capture) = handover.expect("late capture");

    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(a.captured().is_empty(), "{:?}", a.captured());
    tx.send(capture).expect("engine waits for capture");
    eventually("the late backend arms the right edge at once", || {
        a.captured().iter().any(|l| l == "sides right")
    })
    .await;

    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 540),
    })
    .await;
    eventually("control crosses with the late backend", || {
        b.injected().iter().any(|l| l.starts_with("move 2 "))
    })
    .await;

    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_overflow_releases_everything_and_returns_control() {
    let (a, b) = controller_and_receiver().await;
    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 100),
    })
    .await;
    eventually("receiver accepts control", || !b.injected().is_empty()).await;
    a.capture(CaptureEvent::Key {
        usage: HidUsage(0xE1),
        pressed: true,
    })
    .await;
    eventually("shift is held on the receiver", || {
        b.injected().iter().any(|l| l == "key 0xe1 true")
    })
    .await;

    a.capture(CaptureEvent::Overflow).await;
    eventually("receiver releases shift", || {
        b.injected().iter().any(|l| l == "key 0xe1 false")
    })
    .await;
    eventually("controller takes its pointer back", || {
        a.captured().iter().any(|l| l.starts_with("release"))
    })
    .await;

    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn controller_loss_releases_held_keys_on_receiver() {
    let (a, b) = controller_and_receiver().await;
    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 100),
    })
    .await;
    eventually("receiver accepts control", || !b.injected().is_empty()).await;
    // Hold Shift and A, then the controller vanishes without a word.
    for usage in [0xE1, 0x04] {
        a.capture(CaptureEvent::Key {
            usage: HidUsage(usage),
            pressed: true,
        })
        .await;
    }
    eventually("keys are held on the receiver", || {
        b.injected().iter().filter(|l| l.ends_with("true")).count() == 2
    })
    .await;
    a.ep.close();
    // Ordinary keys first, modifiers last.
    eventually("receiver releases everything it injected", || {
        let log = b.injected();
        let releases: Vec<&str> = log
            .iter()
            .map(String::as_str)
            .filter(|l| l.ends_with("false"))
            .collect();
        releases == ["key 0x4 false", "key 0xe1 false"]
    })
    .await;
    b.stop().await;
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpaired_device_cannot_connect_or_inject() {
    let a = Prepared::new("intruder", WIN);
    let b = Prepared::new("receiver", PARROT);
    // A knows B and dials it, but B never paired with A.
    a.trust(&b, Some(Side::Right), true);
    let (a, b) = (a.start(), b.start());
    tokio::time::sleep(Duration::from_millis(2500)).await;
    a.capture(CaptureEvent::Entered {
        side: Side::Right,
        at: Point::new(1919, 100),
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !a.captured().iter().any(|l| l == "sides right"),
        "{:?}",
        a.captured()
    );
    assert!(b.injected().is_empty(), "{:?}", b.injected());
    a.stop().await;
    b.stop().await;
}

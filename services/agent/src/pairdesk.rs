use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mf_network::{
    Discovery, Endpoint, Fingerprint, Mode, PairOutcome, PairingCandidate, Registry, Session,
    sas::format_code, transport::DEFAULT_PORT,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::net::Ctx;

pub const WINDOW: Duration = Duration::from_secs(300);
const DECIDE_WITHIN: Duration = Duration::from_secs(120);

#[derive(Debug, Default)]
pub struct PairDesk {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    listen_until: Option<Instant>,
    busy: Option<String>,
    pending: Option<Pending>,
    last: Option<Value>,
    seq: u64,
}

#[derive(Debug)]
struct Pending {
    name: String,
    fingerprint: Fingerprint,
    code: u32,
    initiator: bool,
    decide: Option<oneshot::Sender<bool>>,
}

impl PairDesk {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn set_listening(&self, open: bool) {
        let mut s = self.lock();
        s.listen_until = open.then(|| Instant::now() + WINDOW);
    }

    pub fn claim_incoming(&self) -> bool {
        let mut s = self.lock();
        let open = s.listen_until.is_some_and(|t| Instant::now() < t);
        if !open || s.busy.is_some() || s.pending.is_some() {
            return false;
        }
        s.busy = Some("a pairing request".into());
        true
    }

    pub fn release(&self) {
        let mut s = self.lock();
        if s.pending.is_none() {
            s.busy = None;
        }
    }

    fn finish(&self, result: &str, peer: Option<(&str, Fingerprint)>, message: String) {
        let mut s = self.lock();
        s.seq += 1;
        s.busy = None;
        s.pending = None;
        s.listen_until = None;
        s.last = Some(json!({
            "seq": s.seq,
            "result": result,
            "name": peer.map(|p| p.0),
            "fingerprint": peer.map(|p| p.1.to_hex()),
            "message": message,
        }));
    }

    pub fn state(&self) -> Value {
        let s = self.lock();
        let now = Instant::now();
        let left = s
            .listen_until
            .filter(|t| *t > now)
            .map(|t| (t - now).as_secs());
        json!({
            "listening": left.is_some(),
            "listen_secs_left": left,
            "busy": s.busy,
            "pending": s.pending.as_ref().map(|p| json!({
                "name": p.name,
                "fingerprint": p.fingerprint.to_hex(),
                "short": p.fingerprint.short(),
                "code": format_code(p.code),
                "initiator": p.initiator,
                "decided": p.decide.is_none(),
            })),
            "last": s.last,
            "seq": s.seq,
        })
    }

    pub fn decide(&self, accept: bool) -> Result<(), String> {
        let mut s = self.lock();
        let p = s
            .pending
            .as_mut()
            .ok_or("no pairing is waiting for a decision")?;
        let tx = p.decide.take().ok_or("already decided")?;
        let _ = tx.send(accept);
        Ok(())
    }

    pub fn start_outgoing(
        self: &Arc<Self>,
        ctx: Arc<Ctx>,
        ep: Endpoint,
        disc: Option<Arc<Discovery>>,
        target: String,
    ) -> Result<(), String> {
        {
            let mut s = self.lock();
            if s.busy.is_some() || s.pending.is_some() {
                return Err("another pairing is already in progress".into());
            }
            s.busy = Some(target.clone());
        }
        let desk = self.clone();
        tokio::spawn(async move {
            let reached = async {
                let addr = locate(disc.as_deref(), &target).await?;
                let reg = Registry::load(&ctx.registry_path()).map_err(|e| e.to_string())?;
                let s = ep
                    .connect(addr, Mode::Pairing, &ctx.device_name, &reg)
                    .await
                    .map_err(|e| {
                        format!("could not reach {target} at {addr}: {e}. Is it waiting for a pairing request?")
                    })?;
                Ok::<_, String>((s, addr))
            }
            .await;
            match reached {
                Ok((session, addr)) => desk.run(ctx, session, addr, true).await,
                Err(e) => desk.finish("failed", None, e),
            }
        });
        Ok(())
    }

    pub async fn run(&self, ctx: Arc<Ctx>, session: Session, addr: SocketAddr, initiator: bool) {
        let cand = match PairingCandidate::new(session, ctx.identity.fingerprint()) {
            Ok(c) => c,
            Err(e) => return self.finish("failed", None, e.to_string()),
        };
        let (name, fp) = (cand.peer_name().to_owned(), cand.peer_fingerprint());
        let (tx, rx) = oneshot::channel();
        {
            let mut s = self.lock();
            s.pending = Some(Pending {
                name: name.clone(),
                fingerprint: fp,
                code: cand.code(),
                initiator,
                decide: Some(tx),
            });
        }
        tracing::info!(peer = %name, code = %format_code(cand.code()), "pairing: waiting for the user to compare codes");
        let accept = matches!(tokio::time::timeout(DECIDE_WITHIN, rx).await, Ok(Ok(true)));
        let peer = Some((name.as_str(), fp));
        match cand.finish(accept).await {
            Ok(PairOutcome::Paired { fingerprint, name }) => {
                let addr = if initiator {
                    addr
                } else {
                    SocketAddr::new(addr.ip(), DEFAULT_PORT)
                };
                match record(&ctx, fingerprint, &name, addr) {
                    Ok(()) => {
                        tracing::info!(peer = %name, %fingerprint, "paired");
                        self.finish(
                            "paired",
                            Some((&name, fingerprint)),
                            format!("paired with {name}"),
                        );
                    }
                    Err(e) => self.finish(
                        "failed",
                        peer,
                        format!("paired, but could not save it: {e}"),
                    ),
                }
            }
            Ok(PairOutcome::RejectedLocally) => self.finish(
                "cancelled",
                peer,
                if accept {
                    "cancelled".into()
                } else {
                    "not paired: the codes were not confirmed here".into()
                },
            ),
            Ok(PairOutcome::RejectedByPeer) => self.finish(
                "rejected",
                peer,
                format!("{name} did not confirm the code; nothing was saved"),
            ),
            Err(e) => self.finish("failed", peer, format!("pairing with {name} failed: {e}")),
        }
    }
}

fn record(ctx: &Ctx, fp: Fingerprint, name: &str, addr: SocketAddr) -> Result<(), String> {
    let path = ctx.registry_path();
    let mut reg = Registry::load(&path).map_err(|e| e.to_string())?;
    reg.add_paired(fp, name);
    reg.set_addr(fp, &addr.to_string());
    reg.save(&path).map_err(|e| e.to_string())
}

async fn locate(disc: Option<&Discovery>, target: &str) -> Result<SocketAddr, String> {
    let explicit = target.parse::<std::net::IpAddr>().is_ok()
        || target.parse::<SocketAddr>().is_ok()
        || target
            .rsplit_once(':')
            .is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    if !explicit && let Some(d) = disc {
        let want = target.to_lowercase().replace('-', "");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let hit = d.seen().into_iter().find(|f| {
                f.name.to_lowercase() == target.to_lowercase()
                    || (!want.is_empty() && f.fingerprint.to_hex().starts_with(&want))
            });
            if let Some(f) = hit {
                return Ok(f.addr);
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    crate::net::resolve(target).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_gates_incoming_and_one_at_a_time() {
        let d = PairDesk::default();
        assert!(!d.claim_incoming(), "closed by default");
        d.set_listening(true);
        assert!(d.state()["listening"].as_bool().unwrap_or(false));
        assert!(d.claim_incoming());
        assert!(!d.claim_incoming(), "only one pairing at a time");
        d.release();
        assert!(d.claim_incoming());
        d.release();
        d.set_listening(false);
        assert!(!d.claim_incoming());
    }

    #[test]
    fn deciding_without_a_pairing_is_an_error() {
        let d = PairDesk::default();
        assert!(d.decide(true).is_err());
    }

    #[test]
    fn finishing_numbers_outcomes_and_closes_the_window() {
        let d = PairDesk::default();
        d.set_listening(true);
        d.finish("failed", None, "x".into());
        let s = d.state();
        assert_eq!(s["seq"], 1);
        assert_eq!(s["last"]["result"], "failed");
        assert_eq!(s["listening"], false);
    }
}

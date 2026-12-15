//! Iroh QUIC endpoints for the desktop and the phone.
//!
//! Each endpoint is its Ed25519 key; QUIC/TLS 1.3 authenticates both keys on
//! every connection, so the phone pins the desktop by dialling its key, and
//! the desktop identifies the phone by the key it authenticated with. A relay
//! only forwards encrypted packets: it can see that two keys talk, and when,
//! but not what they say. Paths (LAN, hole-punched, relayed) can change under
//! a live connection; calls are idempotent for when one cannot.
//!
//! This prototype never uses third-party discovery or relays: callers pass a
//! relay map explicitly (tests run a local relay).
use crate::{
    DeviceId, LinkError,
    pairing::{
        DeviceProfile, DeviceRecord, DeviceRegistry, OfferState, PairRequest, PairingDesk,
        PendingApproval, ProfileRef, QrPayload, Refusal, Sas,
    },
    protocol::{
        ClientFrame, LINK_ALPN, LINK_VERSION, Op, OpError, PAIR_ALPN, PairFrame, RequestId,
        ServerFrame, StepUpProof, frame,
    },
    service::{Clock, Service},
};
use iroh::{
    Endpoint, EndpointAddr, PublicKey, RelayMap, RelayMode, TransportAddr,
    endpoint::{Connection, ConnectionError, QuicTransportConfig, VarInt, presets},
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, watch};

/// Concurrent request streams one phone may open; more wait in QUIC flow
/// control, which is the transport-level backpressure.
pub const MAX_STREAMS: u32 = 16;
/// A pairing connection waits this long at most for the owner to decide.
pub const APPROVAL_WAIT: Duration = Duration::from_secs(120);
/// Tries to rebind the saved desktop port before taking a new one, and the
/// pause between tries (at most about half a second in all).
const SAVED_PORT_ATTEMPTS: u32 = 10;
const SAVED_PORT_RETRY: Duration = Duration::from_millis(50);
const CLOSE_OK: u32 = 0;
const MAX_CONNECTIONS: usize = 64;
const MAX_PAIRING_CONNECTIONS: usize = 8;
const MAX_CONNECTIONS_PER_PHONE: usize = 4;
const INITIAL_REQUEST_WAIT: Duration = Duration::from_secs(10);

fn refusal_code(refusal: Refusal) -> u32 {
    match refusal {
        Refusal::Unknown => 1,
        Refusal::Revoked => 2,
        Refusal::StaleProfile => 3,
    }
}
fn refusal_from_code(code: u64) -> Option<Refusal> {
    match code {
        1 => Some(Refusal::Unknown),
        2 => Some(Refusal::Revoked),
        3 => Some(Refusal::StaleProfile),
        _ => None,
    }
}

/// How an endpoint may reach peers.
#[derive(Clone, Debug)]
pub struct NetConfig {
    /// Relays this endpoint registers with and may use.
    pub relays: Option<RelayMap>,
    /// Use direct IP paths (LAN, hole punching). `false` forces the relay.
    pub direct: bool,
    /// Accept the local test relay's self-signed certificate. Tests only.
    pub insecure_test_relay: bool,
    /// Trust only these DER root certificates for relay TLS (a private CA
    /// or a local proxy). Empty: the embedded public web roots.
    pub relay_roots: Vec<Vec<u8>>,
}

async fn bind(
    secret: Option<SecretKey>,
    net: &NetConfig,
    alpns: Vec<Vec<u8>>,
) -> Result<Endpoint, LinkError> {
    bind_on(secret, net, alpns, None, None).await
}

/// Bind, on `port` (all interfaces, IPv4 and IPv6) if given.
async fn bind_on(
    secret: Option<SecretKey>,
    net: &NetConfig,
    alpns: Vec<Vec<u8>>,
    port: Option<u16>,
    ipv6_port: Option<u16>,
) -> Result<Endpoint, LinkError> {
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(MAX_STREAMS))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .build();
    let mut builder = Endpoint::builder(presets::Minimal)
        .relay_mode(match &net.relays {
            Some(map) => RelayMode::Custom(map.clone()),
            None => RelayMode::Disabled,
        })
        .transport_config(transport)
        .alpns(alpns);
    if let Some(secret) = secret {
        builder = builder.secret_key(secret);
    }
    if !net.direct {
        builder = builder.clear_ip_transports();
    } else if let Some(port) = port {
        let bad = |e: iroh::endpoint::InvalidSocketAddr| LinkError::Connection(e.to_string());
        builder = builder
            .bind_addr(std::net::SocketAddr::from((
                std::net::Ipv4Addr::UNSPECIFIED,
                port,
            )))
            .map_err(bad)?
            .bind_addr(std::net::SocketAddr::from((
                std::net::Ipv6Addr::UNSPECIFIED,
                ipv6_port.unwrap_or(port),
            )))
            .map_err(bad)?;
    }
    if !net.relay_roots.is_empty() {
        builder = builder.ca_tls_config(iroh::tls::CaTlsConfig::custom_roots(
            net.relay_roots
                .iter()
                .map(|der| rustls_pki_types::CertificateDer::from(der.clone())),
        ));
    }
    if net.insecure_test_relay {
        #[cfg(feature = "test-relay")]
        {
            builder = builder.ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify());
        }
        #[cfg(not(feature = "test-relay"))]
        return Err(LinkError::Connection(
            "test relay support is not compiled in".into(),
        ));
    }
    builder
        .bind()
        .await
        .map_err(|e| LinkError::Connection(e.to_string()))
}

fn device_id(key: PublicKey) -> DeviceId {
    DeviceId(*key.as_bytes())
}

fn now_ms(clock: &Clock) -> u64 {
    clock()
}

/// Current security epoch of a profile, or `None` if it no longer exists.
pub type EpochSource = Arc<dyn Fn(&str) -> Option<u64> + Send + Sync>;

/// How a [`Desktop`] stores state and takes effect.
#[derive(Default)]
pub struct DesktopOptions {
    /// Where calls take effect; a synthetic in-memory store if `None`.
    pub backend: Option<Arc<dyn crate::service::Backend>>,
    /// A private directory for paired phones and keys; in memory if `None`.
    pub state_dir: Option<std::path::PathBuf>,
    /// The desktop's people and their epochs; [`Desktop::set_profile_epoch`]
    /// otherwise.
    pub epochs: Option<EpochSource>,
    /// Relay credentials are sent only after an owner approves the phone.
    pub relay_access: Option<crate::pairing::RelayAccess>,
}

struct DesktopState {
    relay_access: Option<crate::pairing::RelayAccess>,
    desk: Mutex<PairingDesk>,
    registry: Mutex<DeviceRegistry>,
    registry_file: Option<crate::store::JsonFile>,
    port: Option<u16>,
    ipv6_port: Option<u16>,
    epochs: Mutex<HashMap<String, u64>>,
    epoch_source: Option<EpochSource>,
    live: Mutex<HashMap<DeviceId, Vec<Connection>>>,
    /// Every connection and stream task, aborted on close.
    tasks: Mutex<tokio::task::JoinSet<()>>,
    closing: AtomicBool,
    changed: watch::Sender<u64>,
    service: Service,
    clock: Clock,
}
impl DesktopState {
    fn notify(&self) {
        self.changed.send_modify(|generation| *generation += 1);
    }
    fn authorize(&self, peer: DeviceId) -> Result<DeviceRecord, Refusal> {
        let epochs = self.epochs.lock().expect("epochs lock").clone();
        let source = self.epoch_source.clone();
        self.registry
            .lock()
            .expect("registry lock")
            .authorize(peer, |profile| match &source {
                Some(source) => source(profile),
                None => epochs.get(profile).copied(),
            })
            .cloned()
    }
    fn spawn(&self, task: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        if self.closing.load(Ordering::Acquire) {
            return;
        }
        while tasks.try_join_next().is_some() {}
        tasks.spawn(task);
    }
    fn save_registry(&self, registry: &DeviceRegistry) -> Result<(), LinkError> {
        match &self.registry_file {
            Some(file) => file
                .save(&crate::store::RegistrySnapshot {
                    port: self.port,
                    ipv6_port: self.ipv6_port,
                    ..registry.snapshot()
                })
                .map_err(|e| LinkError::Io(e.to_string())),
            None => Ok(()),
        }
    }
}

/// The desktop side: accepts pairing and paired-device connections only.
pub struct Desktop {
    endpoint: Endpoint,
    state: Arc<DesktopState>,
    accept: tokio::task::JoinHandle<()>,
}
impl Desktop {
    /// An in-memory desktop over a synthetic store (tests, simulator).
    pub async fn bind(
        secret: Option<SecretKey>,
        net: &NetConfig,
        clock: Clock,
    ) -> Result<Self, LinkError> {
        Self::bind_with(secret, net, clock, DesktopOptions::default()).await
    }

    /// A desktop with a backend and, optionally, saved state. Saved state
    /// that cannot be read (or is from a newer notdot) is an error: nothing
    /// starts, and nothing is overwritten.
    pub async fn bind_with(
        secret: Option<SecretKey>,
        net: &NetConfig,
        clock: Clock,
        options: DesktopOptions,
    ) -> Result<Self, LinkError> {
        // Read saved state before touching the network.
        let mut registry_port = None;
        let mut registry_ipv6_port = None;
        let (registry, registry_file, saved_service) = match &options.state_dir {
            Some(dir) => {
                crate::store::private_dir(dir).map_err(|e| LinkError::Io(e.to_string()))?;
                let (file, saved) = crate::store::JsonFile::open::<crate::store::RegistrySnapshot>(
                    dir,
                    crate::store::REGISTRY_FILE,
                )
                .map_err(|e| LinkError::Io(e.to_string()))?;
                let (service_file, service_saved) = crate::store::JsonFile::open::<
                    crate::service::ServiceSnapshot,
                >(
                    dir, crate::store::SERVICE_FILE
                )
                .map_err(|e| LinkError::Io(e.to_string()))?;
                let saved = saved.unwrap_or_default();
                registry_port = saved.port;
                registry_ipv6_port = saved.ipv6_port;
                (
                    DeviceRegistry::restore(saved),
                    Some(file),
                    Some((service_file, service_saved.unwrap_or_default())),
                )
            }
            None => (DeviceRegistry::default(), None, None),
        };
        let alpns = vec![PAIR_ALPN.to_vec(), LINK_ALPN.to_vec()];
        // Reuse the saved port when possible, so phones keep reaching the
        // address they saved. Right after a close the OS may not have released
        // it yet, so retry briefly (bounded) before taking a new one; another
        // app may also have taken it for good.
        let saved_port = registry_port;
        let mut endpoint = None;
        if let Some(port) = saved_port {
            for attempt in 0..SAVED_PORT_ATTEMPTS {
                if attempt > 0 {
                    tokio::time::sleep(SAVED_PORT_RETRY).await;
                }
                if let Ok(bound) = bind_on(
                    secret.clone(),
                    net,
                    alpns.clone(),
                    Some(port),
                    registry_ipv6_port,
                )
                .await
                {
                    endpoint = Some(bound);
                    break;
                }
            }
        }
        let endpoint = match endpoint {
            Some(endpoint) => endpoint,
            None => bind(secret, net, alpns).await?,
        };
        let sockets = endpoint.bound_sockets();
        let port = sockets
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| sockets.first())
            .map(|a| a.port());
        let ipv6_port = sockets.iter().find(|a| a.is_ipv6()).map(|a| a.port());
        let id = device_id(endpoint.id());
        let service = match options.backend {
            Some(backend) => Service::with_backend(id, clock.clone(), backend),
            None => Service::new(id, clock.clone()),
        };
        if let Some((file, snapshot)) = saved_service {
            let paired = |device: &DeviceId| registry.get(device).is_some();
            if let Err(error) = service.restore(snapshot, Arc::new(file), &paired) {
                endpoint.close().await;
                return Err(LinkError::Io(error));
            }
        }
        let state = Arc::new(DesktopState {
            relay_access: options.relay_access,
            desk: Mutex::new(PairingDesk::new(id)),
            registry: Mutex::new(registry),
            registry_file,
            port,
            ipv6_port,
            epochs: Mutex::new(HashMap::new()),
            epoch_source: options.epochs,
            live: Mutex::new(HashMap::new()),
            tasks: Mutex::new(tokio::task::JoinSet::new()),
            closing: AtomicBool::new(false),
            changed: watch::channel(0).0,
            service,
            clock,
        });
        if state.registry_file.is_some()
            && (port != registry_port || ipv6_port != registry_ipv6_port)
        {
            let saved = {
                let registry = state.registry.lock().expect("registry lock");
                state.save_registry(&registry)
            };
            if let Err(error) = saved {
                endpoint.close().await;
                return Err(error);
            }
        }
        let accept = tokio::spawn(accept_loop(endpoint.clone(), state.clone()));
        Ok(Self {
            endpoint,
            state,
            accept,
        })
    }

    pub fn id(&self) -> DeviceId {
        device_id(self.endpoint.id())
    }

    /// Wait until the endpoint has a relay connection (if any relay).
    pub async fn online(&self) {
        self.endpoint.online().await;
    }

    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    pub fn service(&self) -> &Service {
        &self.state.service
    }

    pub fn set_profile_epoch(&self, profile: &str, epoch: u64) {
        self.state
            .epochs
            .lock()
            .expect("epochs lock")
            .insert(profile.to_owned(), epoch);
        self.state.notify();
    }

    /// Owner action: show a QR for one phone. Network hints are added from
    /// the endpoint's current addresses.
    pub fn create_offer(
        &self,
        profile: ProfileRef,
        device_profile: DeviceProfile,
        ttl_ms: u64,
    ) -> Result<QrPayload, LinkError> {
        let now = now_ms(&self.state.clock);
        let mut qr = self.state.desk.lock().expect("desk lock").create_offer(
            profile,
            device_profile,
            now,
            ttl_ms,
        )?;
        let addr = self.endpoint.addr();
        qr.relay = self
            .state
            .relay_access
            .as_ref()
            .map(|access| access.url.clone())
            .or_else(|| addr.relay_urls().next().map(ToString::to_string));
        qr.direct = addr.ip_addrs().copied().take(8).collect();
        Ok(qr)
    }

    pub fn pending(&self) -> Vec<PendingApproval> {
        self.state
            .desk
            .lock()
            .expect("desk lock")
            .pending()
            .cloned()
            .collect()
    }

    /// Owner approves after comparing codes. Saved before it takes effect.
    pub fn approve(&self, pending: &PendingApproval) -> Result<DeviceRecord, LinkError> {
        let now = now_ms(&self.state.clock);
        let record = {
            let mut desk = self.state.desk.lock().expect("desk lock");
            let mut registry = self.state.registry.lock().expect("registry lock");
            if !desk.pending().any(|entry| entry == pending) {
                return Err(LinkError::OfferUnavailable);
            }
            let previous = registry.get(&pending.device).cloned();
            let was_revoked = registry.authorize(pending.device, |_| None) == Err(Refusal::Revoked);
            let record = desk.approve(&pending.offer, &mut registry, now)?;
            // The registry lock prevents authorisation during replacement.
            // Never discard the prior grant for an invalid or expired offer.
            if let Err(error) = self
                .state
                .service
                .replace_pairing(record.device, || self.state.save_registry(&registry))
            {
                // Not saved, so not paired.
                registry.remove(&pending.device);
                if let Some(previous) = previous {
                    let _ = registry.insert_restored(previous);
                }
                if was_revoked {
                    registry.revoke(pending.device);
                }
                return Err(error);
            }
            record
        };
        self.state.notify();
        Ok(record)
    }

    /// Paired phones, for the owner's screens.
    pub fn devices(&self) -> Vec<DeviceRecord> {
        self.state.registry.lock().expect("registry lock").list()
    }

    pub fn deny(&self, pending: &PendingApproval) {
        self.state
            .desk
            .lock()
            .expect("desk lock")
            .deny(&pending.offer);
        self.state.notify();
    }

    /// Remove a phone and drop its live connections at once. It takes
    /// effect in memory even if it cannot be saved (the error says so).
    pub fn revoke(&self, device: DeviceId) -> Result<(), LinkError> {
        // Hold the live lock across the registry change: serve_link
        // registers and re-checks under the same lock, so no connection
        // can slip between revocation and the close below.
        let mut live = self.state.live.lock().expect("live lock");
        let saved = {
            let mut registry = self.state.registry.lock().expect("registry lock");
            registry.revoke(device);
            self.state.save_registry(&registry)
        };
        let forgotten = self.state.service.forget_device(device);
        let connections = live.remove(&device).unwrap_or_default();
        drop(live);
        for connection in connections {
            connection.close(VarInt::from_u32(refusal_code(Refusal::Revoked)), b"revoked");
        }
        self.state.notify();
        saved.and(forgotten)
    }

    /// Owner action: end a phone's sensitive-action grant now.
    pub fn withdraw_sensitive(&self, device: DeviceId) -> Result<(), LinkError> {
        self.state.service.withdraw_sensitive(device)
    }

    /// Owner action: allow an owner phone with an attested step-up key to
    /// make sensitive requests until `until_ms`, each still needing a fresh
    /// step-up. Refused for member phones and phones without a key.
    pub fn grant_sensitive(&self, device: DeviceId, until_ms: u64) -> Result<(), LinkError> {
        let registry = self.state.registry.lock().expect("registry lock");
        let record = registry
            .get(&device)
            .ok_or(LinkError::Refused(Refusal::Unknown))?;
        if record.device_profile != DeviceProfile::Owner {
            return Err(LinkError::Forbidden);
        }
        self.state.service.grant_sensitive(device, until_ms)
    }

    /// Which platform evidence this desktop accepts for step-up keys.
    pub fn set_attestation_policy(&self, policy: crate::attest::AttestationPolicy) {
        self.state.service.set_attestation_policy(policy);
    }

    /// A phone's verified step-up protection and grant, for the owner.
    pub fn step_up_state(&self, device: DeviceId) -> Option<crate::stepup::StepUpState> {
        self.state.service.step_up_state(device)
    }

    /// Stop: no more connections, calls or saves from this desktop. A call
    /// that was running stays written down as running, so after a restart
    /// it reads as interrupted.
    pub async fn close(self) {
        self.state.closing.store(true, Ordering::Release);
        self.accept.abort();
        self.state.service.shutdown();
        // Wait for the accepting task's endpoint clone to be dropped before
        // a replacement binds. Aborting alone only schedules cancellation.
        let _ = self.accept.await;
        let mut tasks = {
            let mut owned = self.state.tasks.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *owned)
        };
        tasks.shutdown().await;
        // Aborting serve_link skips its normal live-map cleanup. These
        // connections retain Endpoint clones and therefore its UDP sockets.
        self.state
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.endpoint.close().await;
        drop(self.endpoint);
        drop(self.state);
    }
}

async fn accept_loop(endpoint: Endpoint, state: Arc<DesktopState>) {
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let pairing = Arc::new(Semaphore::new(MAX_PAIRING_CONNECTIONS));
    while let Some(incoming) = endpoint.accept().await {
        let Ok(connection_slot) = connections.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let pairing = pairing.clone();
        let task_state = state.clone();
        let state = state.clone();
        task_state.spawn(async move {
            let _connection_slot = connection_slot;
            let Ok(Ok(connection)) = tokio::time::timeout(INITIAL_REQUEST_WAIT, incoming).await
            else {
                return;
            };
            let peer = device_id(connection.remote_id());
            match connection.alpn() {
                alpn if alpn == PAIR_ALPN => {
                    let Ok(_pairing_slot) = pairing.try_acquire() else {
                        connection.close(VarInt::from_u32(CLOSE_OK), b"pairing busy");
                        return;
                    };
                    serve_pairing(connection, peer, state).await;
                }
                alpn if alpn == LINK_ALPN => serve_link(connection, peer, state).await,
                _ => connection.close(VarInt::from_u32(CLOSE_OK), b"unknown protocol"),
            }
        });
    }
}

async fn serve_pairing(connection: Connection, peer: DeviceId, state: Arc<DesktopState>) {
    let Ok(Ok((mut send, mut recv))) =
        tokio::time::timeout(INITIAL_REQUEST_WAIT, connection.accept_bi()).await
    else {
        return;
    };
    let reply = async {
        let request: PairRequest =
            tokio::time::timeout(INITIAL_REQUEST_WAIT, frame::read(&mut recv))
                .await
                .map_err(|_| LinkError::BadRequest("pairing request timed out"))??
                .ok_or(LinkError::BadRequest("empty pairing stream"))?;
        let now = now_ms(&state.clock);
        let pending = state
            .desk
            .lock()
            .expect("desk lock")
            .submit(peer, &request, now)?;
        state.notify();
        frame::write(&mut send, &PairFrame::AwaitingApproval { sas: pending.sas }).await?;
        let mut changed = state.changed.subscribe();
        let deadline = tokio::time::Instant::now() + APPROVAL_WAIT;
        loop {
            let decision = state
                .desk
                .lock()
                .expect("desk lock")
                .state(&pending.offer)
                .cloned();
            match decision {
                Some(OfferState::Approved(device)) if device == peer => {
                    let record = state
                        .registry
                        .lock()
                        .expect("registry lock")
                        .get(&peer)
                        .cloned()
                        .ok_or(LinkError::Denied)?;
                    return Ok(PairFrame::Approved {
                        profile: record.profile.id,
                        scopes: record.scopes.into_iter().collect(),
                        relay_access: state.relay_access.clone(),
                    });
                }
                Some(OfferState::AwaitingApproval(_)) => {}
                Some(OfferState::Denied) => return Ok(PairFrame::Denied),
                _ => return Err(LinkError::OfferUnavailable),
            }
            if tokio::time::timeout_at(deadline, changed.changed())
                .await
                .is_err()
            {
                return Err(LinkError::OfferUnavailable);
            }
        }
    }
    .await;
    let reply = reply.unwrap_or_else(|error| PairFrame::Rejected {
        reason: error.to_string(),
    });
    if frame::write(&mut send, &reply).await.is_ok() && send.finish().is_ok() {
        // Let the phone read the outcome before the connection goes away.
        let _ = tokio::time::timeout(Duration::from_secs(5), connection.closed()).await;
    }
}

async fn serve_link(connection: Connection, peer: DeviceId, state: Arc<DesktopState>) {
    if let Err(refusal) = state.authorize(peer) {
        connection.close(
            VarInt::from_u32(refusal_code(refusal)),
            refusal.to_string().as_bytes(),
        );
        return;
    }
    {
        // Register, then re-check under the same lock `revoke` takes, so a
        // revocation between the first check and here still closes us.
        let mut live = state.live.lock().expect("live lock");
        if let Err(refusal) = state.authorize(peer) {
            drop(live);
            connection.close(
                VarInt::from_u32(refusal_code(refusal)),
                refusal.to_string().as_bytes(),
            );
            return;
        }
        let connections = live.entry(peer).or_default();
        if connections.len() >= MAX_CONNECTIONS_PER_PHONE {
            drop(live);
            connection.close(VarInt::from_u32(CLOSE_OK), b"too many connections");
            return;
        }
        connections.push(connection.clone());
    }
    while let Ok((mut send, mut recv)) = connection.accept_bi().await {
        let state = state.clone();
        let connection = connection.clone();
        state.clone().spawn(async move {
            let Ok(Ok(Some(request))) =
                tokio::time::timeout(INITIAL_REQUEST_WAIT, frame::read::<ClientFrame>(&mut recv))
                    .await
            else {
                return;
            };
            // Re-check on every call: revocation and epochs apply at once.
            let record = match state.authorize(peer) {
                Ok(record) => record,
                Err(refusal) => {
                    connection.close(
                        VarInt::from_u32(refusal_code(refusal)),
                        refusal.to_string().as_bytes(),
                    );
                    return;
                }
            };
            let reply = match request {
                ClientFrame::Call {
                    id,
                    op: op @ Op::VoiceTurn { .. },
                    ..
                } => {
                    serve_voice_turn(&state, &record, id, op, &mut send, &mut recv).await;
                    return;
                }
                ClientFrame::BeginVoice { id } | ClientFrame::BeginInterruption { id } => {
                    let interruption = matches!(request, ClientFrame::BeginInterruption { .. });
                    serve_live_upload(&state, &record, id, &mut send, &mut recv, interruption)
                        .await;
                    return;
                }
                ClientFrame::Resume { id, next } => {
                    match state.service.voice_resume(&peer, id, next) {
                        Ok(stream) => pump(stream, &mut send).await,
                        Err(frame) => {
                            if frame::write(&mut send, &frame).await.is_ok() {
                                let _ = send.finish();
                            }
                        }
                    }
                    return;
                }
                ClientFrame::Audio { id, .. }
                | ClientFrame::FinishVoice { id, .. }
                | ClientFrame::FinishInterruption { id, .. } => ServerFrame::Failed {
                    id,
                    error: OpError::BadRequest {
                        reason: "audio without a voice turn".into(),
                    },
                },
                ClientFrame::Hello { versions } if versions.contains(&LINK_VERSION) => {
                    ServerFrame::Welcome {
                        version: LINK_VERSION,
                    }
                }
                ClientFrame::Hello { .. } => ServerFrame::Failed {
                    id: RequestId(0),
                    error: OpError::UnsupportedVersion {
                        supported: vec![LINK_VERSION],
                    },
                },
                ClientFrame::Call { id, op, step_up } => {
                    state.service.call(&record, id, op, step_up).await
                }
                ClientFrame::Cancel { id } => ServerFrame::CancelAck {
                    id,
                    found: state.service.cancel(&peer, id),
                },
            };
            let written = match frame::write(&mut send, &reply).await {
                // Never drop a call silently: say why instead.
                Err(LinkError::FrameTooLarge) => {
                    let refusal = ServerFrame::Failed {
                        id: reply.id().unwrap_or(RequestId(0)),
                        error: OpError::BadRequest {
                            reason: "reply too large".into(),
                        },
                    };
                    frame::write(&mut send, &refusal).await
                }
                other => other,
            };
            if written.is_ok() {
                let _ = send.finish();
            }
        });
    }
    if let Some(list) = state.live.lock().expect("live lock").get_mut(&peer) {
        list.retain(|c| c.stable_id() != connection.stable_id());
    }
}

/// Longest wait for a voice request's audio once its call has arrived.
pub const VOICE_UPLOAD_WAIT: Duration = Duration::from_secs(30);

/// Read a voice turn's audio, check it against its call and stream the
/// reply. A dropped stream stops only this delivery, never the turn.
async fn serve_voice_turn(
    state: &Arc<DesktopState>,
    record: &DeviceRecord,
    id: RequestId,
    op: Op,
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
) {
    let refuse = async |send: &mut iroh::endpoint::SendStream, frame: ServerFrame| {
        if frame::write(send, &frame).await.is_ok() {
            let _ = send.finish();
        }
    };
    let known = match state.service.voice_admit(record, id, &op) {
        Ok(known) => known,
        Err(frame) => return refuse(send, frame).await,
    };
    let Op::VoiceTurn {
        rate,
        samples,
        sha256,
    } = &op
    else {
        return;
    };
    let expected = *samples as usize * 2;
    let upload = async {
        let mut pcm = Vec::with_capacity(expected);
        while pcm.len() < expected {
            match frame::read::<ClientFrame>(recv).await? {
                Some(ClientFrame::Audio {
                    id: chunk,
                    pcm: bytes,
                }) if chunk == id
                    && bytes.len() <= crate::voice::AUDIO_CHUNK_BYTES
                    && pcm.len() + bytes.len() <= expected =>
                {
                    pcm.extend_from_slice(&bytes)
                }
                _ => return Err(LinkError::BadRequest("unexpected voice upload frame")),
            }
        }
        Ok(pcm)
    };
    let pcm = match tokio::time::timeout(VOICE_UPLOAD_WAIT, upload).await {
        Ok(Ok(pcm)) => pcm,
        // A cut-off upload never started anything; the phone sends it again.
        Ok(Err(LinkError::Io(_))) | Err(_) => return,
        Ok(Err(_)) => {
            return refuse(
                send,
                ServerFrame::Failed {
                    id,
                    error: OpError::BadRequest {
                        reason: "the request audio did not match its call".into(),
                    },
                },
            )
            .await;
        }
    };
    if crate::voice::audio_digest(&pcm) != *sha256 {
        return refuse(
            send,
            ServerFrame::Failed {
                id,
                error: OpError::BadRequest {
                    reason: "the request audio did not match its call".into(),
                },
            },
        )
        .await;
    }
    let stream = match known {
        Some(stream) => stream,
        None => {
            let audio = crate::voice::VoiceAudio {
                rate: *rate,
                samples: crate::voice::samples(&pcm).unwrap_or_default(),
            };
            match state.service.voice_start(record, id, op, audio, None) {
                Ok(stream) => stream,
                Err(frame) => return refuse(send, frame).await,
            }
        }
    };
    pump(stream, send).await;
}

async fn serve_live_upload(
    state: &DesktopState,
    record: &DeviceRecord,
    id: RequestId,
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
    interruption: bool,
) {
    let reply = async {
        if !record.allows(crate::pairing::Scope::Converse) {
            return Err(OpError::Forbidden);
        }
        let (chunks, receiver) = tokio::sync::mpsc::channel(16);
        let _reservation = if interruption {
            Some(state.service.reserve_interruption(record)?)
        } else {
            None
        };
        let mut preparation = if interruption {
            state.service.prepare_interruption(record, receiver)
        } else {
            state.service.prepare_voice(record, id, receiver)
        };
        let mut complete_feed = true;
        let limit = crate::voice::MAX_INTERRUPT_BYTES * 4;
        let upload = async {
            let mut pcm = Vec::new();
            loop {
                match frame::read::<ClientFrame>(recv).await {
                    Ok(Some(ClientFrame::Audio {
                        id: chunk_id,
                        pcm: chunk,
                    })) if chunk_id == id
                        && valid_upload_chunk(&chunk, pcm.len())
                        && (!interruption || pcm.len() + chunk.len() <= limit) =>
                    {
                        pcm.extend_from_slice(&chunk);
                        // A slow recogniser must not stall the encrypted upload.
                        // Never use a partial transcript after losing a chunk.
                        complete_feed = complete_feed && feed_recogniser(&chunks, chunk);
                    }
                    Ok(Some(ClientFrame::FinishVoice {
                        id: finish_id,
                        samples,
                        sha256,
                    })) if !interruption
                        && finish_id == id
                        && !pcm.is_empty()
                        && pcm.len() / 2 == samples as usize
                        && crate::voice::audio_digest(&pcm) == sha256 =>
                    {
                        return Ok(Some((pcm, samples, sha256, None)));
                    }
                    Ok(Some(ClientFrame::FinishInterruption {
                        id: finish_id,
                        samples,
                        sha256,
                        reply,
                    })) if interruption
                        && finish_id == id
                        && !pcm.is_empty()
                        && pcm.len() / 2 == samples as usize
                        && !reply.is_empty()
                        && reply.len() <= crate::voice::MAX_INTERRUPT_REPLY_BYTES
                        && crate::voice::audio_digest(&pcm) == sha256 =>
                    {
                        return Ok(Some((pcm, samples, sha256, Some(reply))));
                    }
                    Ok(None) | Err(LinkError::Io(_)) => return Ok(None),
                    _ => {
                        return Err(OpError::BadRequest {
                            reason: "invalid voice upload".into(),
                        });
                    }
                }
            }
        };
        let (upload, early_result) = {
            let wait = if interruption {
                Duration::from_secs(6)
            } else {
                VOICE_UPLOAD_WAIT
            };
            let upload = tokio::time::timeout(wait, upload);
            tokio::pin!(upload);
            tokio::select! {
                result = &mut preparation => (upload.await, Some(result)),
                result = &mut upload => (result, None),
            }
        };
        let Ok(upload) = upload else { return Ok(()) };
        let Some((pcm, samples, sha256, reply)) = upload? else {
            return Ok(());
        };
        // EOF tells the recogniser to finalise only after the seal is verified.
        drop(chunks);
        if !complete_feed {
            preparation = Box::pin(std::future::ready(None));
        } else if let Some(result) = early_result {
            preparation = Box::pin(std::future::ready(result));
        }
        let record = state
            .authorize(record.device)
            .map_err(|_| OpError::Forbidden)?;
        let rate = crate::voice::VOICE_RATE;
        let op = Op::VoiceTurn {
            rate,
            samples,
            sha256,
        };
        let audio = crate::voice::VoiceAudio {
            rate,
            samples: crate::voice::samples(&pcm).unwrap_or_default(),
        };
        if let Some(reply) = reply {
            let heard = match tokio::time::timeout(Duration::from_secs(5), preparation).await {
                Ok(Some(result)) => result?,
                Ok(None) => {
                    state
                        .service
                        .recognise_buffered_interruption(&record, audio)
                        .await?
                }
                Err(_) => return Err(OpError::Busy),
            };
            let record = state
                .authorize(record.device)
                .map_err(|_| OpError::Forbidden)?;
            let result = state
                .service
                .interruption_result(&record, id, sha256, &heard, &reply);
            frame::write(send, &result).await.ok();
            let _ = send.finish();
            return Ok(());
        }
        match state
            .service
            .voice_start(&record, id, op, audio, Some(preparation))
        {
            Ok(stream) => pump(stream, send).await,
            Err(frame) => {
                if frame::write(send, &frame).await.is_ok() {
                    let _ = send.finish();
                }
            }
        }
        Ok(())
    }
    .await;
    if let Err(error) = reply
        && frame::write(send, &ServerFrame::Failed { id, error })
            .await
            .is_ok()
    {
        let _ = send.finish();
    }
}

fn feed_recogniser(chunks: &tokio::sync::mpsc::Sender<Vec<u8>>, chunk: Vec<u8>) -> bool {
    chunks.try_send(chunk).is_ok()
}

fn valid_upload_chunk(chunk: &[u8], previous_bytes: usize) -> bool {
    !chunk.is_empty()
        && chunk.len().is_multiple_of(2)
        && chunk.len() <= crate::voice::AUDIO_CHUNK_BYTES
        && previous_bytes + chunk.len() <= crate::voice::MAX_VOICE_SAMPLES as usize * 2
}

async fn pump(mut stream: crate::voice::VoiceStream, send: &mut iroh::endpoint::SendStream) {
    while let Some(frame) = stream.next().await {
        if frame::write(send, &frame).await.is_err() {
            return;
        }
    }
    let _ = send.finish();
}

/// An in-progress upload. Dropping it before finish leaves no committed turn.
pub struct VoiceUpload {
    id: RequestId,
    send: iroh::endpoint::SendStream,
    recv: iroh::endpoint::RecvStream,
    link: Link,
    bytes: usize,
    hash: sha2::Sha256,
}

impl VoiceUpload {
    pub async fn send_pcm(&mut self, pcm: &[u8]) -> Result<(), LinkError> {
        use sha2::Digest;
        if !valid_upload_chunk(pcm, self.bytes) {
            return Err(LinkError::BadRequest("invalid voice upload chunk"));
        }
        frame::write(
            &mut self.send,
            &ClientFrame::Audio {
                id: self.id,
                pcm: pcm.to_vec(),
            },
        )
        .await?;
        self.bytes += pcm.len();
        self.hash.update(pcm);
        Ok(())
    }

    pub async fn finish(self) -> Result<VoiceReplies, LinkError> {
        self.seal(None).await
    }

    pub async fn finish_interruption(
        self,
        reply: String,
        pcm: &[u8],
    ) -> Result<VoiceReplies, LinkError> {
        use sha2::Digest;
        if self.bytes != pcm.len()
            || self.hash.clone().finalize().as_slice() != crate::voice::audio_digest(pcm)
        {
            return Err(LinkError::BadRequest(
                "interruption audio differs from its upload",
            ));
        }
        self.seal(Some(reply)).await
    }

    async fn seal(mut self, reply: Option<String>) -> Result<VoiceReplies, LinkError> {
        use sha2::Digest;
        if self.bytes == 0 {
            return Err(LinkError::BadRequest("empty voice upload"));
        }
        let id = self.id;
        let samples = (self.bytes / 2) as u32;
        let sha256 = self.hash.finalize().into();
        let frame = match reply {
            Some(reply) => ClientFrame::FinishInterruption {
                id,
                samples,
                sha256,
                reply,
            },
            None => ClientFrame::FinishVoice {
                id,
                samples,
                sha256,
            },
        };
        frame::write(&mut self.send, &frame).await?;
        self.send.finish().map_err(|e| self.link.error(e))?;
        Ok(VoiceReplies {
            link: self.link,
            recv: self.recv,
        })
    }
}

/// Where a connection's packets currently go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Directly over IP (same network, or hole-punched).
    Direct,
    /// Through the relay.
    Relay,
    Unknown,
}

/// The phone side.
pub struct Phone {
    endpoint: Endpoint,
}

/// A pairing in progress: show `sas`, then await the desktop's decision.
pub struct Pairing {
    pub sas: Sas,
    connection: Connection,
    recv: iroh::endpoint::RecvStream,
}
impl Pairing {
    pub async fn outcome(mut self) -> Result<PairFrame, LinkError> {
        let outcome = frame::read::<PairFrame>(&mut self.recv)
            .await?
            .ok_or(LinkError::Connection("pairing ended".into()))?;
        self.connection.close(VarInt::from_u32(CLOSE_OK), b"done");
        Ok(outcome)
    }
}

pub use iroh::SecretKey;

/// A relay map holding one relay URL (as carried in a QR code). Plain
/// `http` relays (a local development relay) are refused unless allowed.
pub fn relay_map(url: &str, allow_plain_http: bool) -> Result<RelayMap, LinkError> {
    let url: iroh::RelayUrl = url.parse().map_err(|_| LinkError::BadQr("relay url"))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_plain_http => {}
        _ => return Err(LinkError::BadQr("relay must use https")),
    }
    Ok(RelayMap::from(url))
}

/// The same address with only its relay paths, to force the relay route.
pub fn relay_only(addr: &EndpointAddr) -> EndpointAddr {
    EndpointAddr::from_parts(
        addr.id,
        addr.addrs
            .iter()
            .filter(|a| matches!(a, TransportAddr::Relay(_)))
            .cloned(),
    )
}

/// Build the desktop's address from a scanned QR. The key is what is
/// trusted; the hints only help find it.
pub fn desktop_addr(qr: &QrPayload) -> Result<EndpointAddr, LinkError> {
    paired_addr(&crate::pairing::PairedDesktop::from_qr(qr))
}

/// The paired desktop's address, from the phone's stored record.
pub fn paired_addr(paired: &crate::pairing::PairedDesktop) -> Result<EndpointAddr, LinkError> {
    let key =
        PublicKey::from_bytes(&paired.desktop.0).map_err(|_| LinkError::BadQr("desktop key"))?;
    let mut addrs: Vec<TransportAddr> = paired
        .direct
        .iter()
        .copied()
        .map(TransportAddr::Ip)
        .collect();
    if let Some(relay) = &paired.relay {
        addrs.push(TransportAddr::Relay(
            relay.parse().map_err(|_| LinkError::BadQr("relay url"))?,
        ));
    }
    Ok(EndpointAddr::from_parts(key, addrs))
}

impl Phone {
    pub async fn bind(secret: Option<SecretKey>, net: &NetConfig) -> Result<Self, LinkError> {
        Ok(Self {
            endpoint: bind(secret, net, Vec::new()).await?,
        })
    }

    pub fn id(&self) -> DeviceId {
        device_id(self.endpoint.id())
    }

    pub async fn online(&self) {
        self.endpoint.online().await;
    }

    /// Tell the transport that a platform-managed network path changed.
    pub async fn network_changed(&self) {
        self.endpoint.network_change().await;
    }

    /// The phone's identity key, for its platform keystore. The prototype
    /// keeps it in memory; it never leaves the phone.
    pub fn secret(&self) -> SecretKey {
        self.endpoint.secret_key().clone()
    }

    /// Start pairing with a scanned QR. `addr` is normally
    /// [`desktop_addr`]`(qr)`; its key must be the QR's desktop key.
    pub async fn pair(
        &self,
        qr: &QrPayload,
        addr: EndpointAddr,
        name: &str,
    ) -> Result<Pairing, LinkError> {
        if device_id(addr.id) != qr.desktop {
            return Err(LinkError::BadQr("address is not the QR's desktop"));
        }
        let (request, sas) = crate::pairing::phone_request(qr, self.id(), name);
        let connection = self
            .endpoint
            .connect(addr, PAIR_ALPN)
            .await
            .map_err(|e| LinkError::Connection(e.to_string()))?;
        let (mut send, mut recv) = connection
            .open_bi()
            .await
            .map_err(|e| LinkError::Connection(e.to_string()))?;
        frame::write(&mut send, &request).await?;
        send.finish().map_err(LinkError::io)?;
        match frame::read::<PairFrame>(&mut recv).await? {
            Some(PairFrame::AwaitingApproval { sas: desktop_sas }) if desktop_sas == sas => {
                Ok(Pairing {
                    sas,
                    connection,
                    recv,
                })
            }
            Some(PairFrame::AwaitingApproval { .. }) => {
                Err(LinkError::Connection("comparison codes differ".into()))
            }
            Some(PairFrame::Rejected { reason }) => Err(LinkError::Connection(reason)),
            other => Err(LinkError::Connection(format!("unexpected {other:?}"))),
        }
    }

    pub async fn connect(&self, addr: EndpointAddr) -> Result<Link, LinkError> {
        let connection = self
            .endpoint
            .connect(addr, LINK_ALPN)
            .await
            .map_err(|e| LinkError::Connection(e.to_string()))?;
        let link = Link { connection };
        match link
            .request(&ClientFrame::Hello {
                versions: vec![LINK_VERSION],
            })
            .await?
        {
            ServerFrame::Welcome { .. } => Ok(link),
            other => Err(LinkError::Connection(format!("handshake: {other:?}"))),
        }
    }

    pub async fn close(self) {
        self.endpoint.close().await;
    }
}

/// An authorised connection to the desktop.
#[derive(Clone)]
pub struct Link {
    connection: Connection,
}

/// A voice turn's reply frames as they arrive: events, then one final frame.
pub struct VoiceReplies {
    link: Link,
    recv: iroh::endpoint::RecvStream,
}
impl VoiceReplies {
    /// The next frame, or `None` once the stream has ended cleanly.
    pub async fn next(&mut self) -> Result<Option<ServerFrame>, LinkError> {
        frame::read::<ServerFrame>(&mut self.recv)
            .await
            .map_err(|e| self.link.error(e))
    }
}
impl Link {
    /// Stable identity of this local QUIC connection for coordinating reconnects.
    pub fn connection_id(&self) -> usize {
        self.connection.stable_id()
    }

    pub fn is_closed(&self) -> bool {
        self.connection.close_reason().is_some()
    }

    fn error(&self, error: impl std::fmt::Display) -> LinkError {
        if let Some(ConnectionError::ApplicationClosed(close)) = self.connection.close_reason()
            && let Some(refusal) = refusal_from_code(close.error_code.into_inner())
        {
            return LinkError::Refused(refusal);
        }
        LinkError::Connection(error.to_string())
    }

    async fn request(&self, request: &ClientFrame) -> Result<ServerFrame, LinkError> {
        let (mut send, mut recv) = self.connection.open_bi().await.map_err(|e| self.error(e))?;
        frame::write(&mut send, request)
            .await
            .map_err(|e| self.error(e))?;
        send.finish().map_err(|e| self.error(e))?;
        frame::read::<ServerFrame>(&mut recv)
            .await
            .map_err(|e| self.error(e))?
            .ok_or_else(|| self.error("stream ended without a reply"))
    }

    pub async fn call(
        &self,
        id: RequestId,
        op: Op,
        step_up: Option<StepUpProof>,
    ) -> Result<ServerFrame, LinkError> {
        self.request(&ClientFrame::Call { id, op, step_up }).await
    }

    /// Send one voice request and return its reply as it streams in.
    /// `pcm` is 16 kHz mono PCM16 little-endian.
    pub async fn voice_turn(&self, id: RequestId, pcm: &[u8]) -> Result<VoiceReplies, LinkError> {
        if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
            return Err(LinkError::BadRequest(
                "voice audio must be whole PCM16 samples",
            ));
        }
        let op = Op::VoiceTurn {
            rate: crate::voice::VOICE_RATE,
            samples: u32::try_from(pcm.len() / 2).map_err(|_| LinkError::BadRequest("too long"))?,
            sha256: crate::voice::audio_digest(pcm),
        };
        let (mut send, recv) = self.connection.open_bi().await.map_err(|e| self.error(e))?;
        frame::write(
            &mut send,
            &ClientFrame::Call {
                id,
                op,
                step_up: None,
            },
        )
        .await
        .map_err(|e| self.error(e))?;
        // The computer may refuse before reading the audio (and stop this
        // upload); its refusal is then the reply, so read it either way.
        let mut uploaded = true;
        for chunk in pcm.chunks(crate::voice::AUDIO_CHUNK_BYTES) {
            if frame::write(
                &mut send,
                &ClientFrame::Audio {
                    id,
                    pcm: chunk.to_vec(),
                },
            )
            .await
            .is_err()
            {
                uploaded = false;
                break;
            }
        }
        if uploaded {
            let _ = send.finish();
        }
        Ok(VoiceReplies {
            link: self.clone(),
            recv,
        })
    }

    /// Open a capture upload on the authenticated link.
    pub async fn begin_voice_upload(&self, id: RequestId) -> Result<VoiceUpload, LinkError> {
        self.open_voice_upload(id, ClientFrame::BeginVoice { id })
            .await
    }

    pub async fn begin_interruption_upload(&self, id: RequestId) -> Result<VoiceUpload, LinkError> {
        self.open_voice_upload(id, ClientFrame::BeginInterruption { id })
            .await
    }

    async fn open_voice_upload(
        &self,
        id: RequestId,
        begin: ClientFrame,
    ) -> Result<VoiceUpload, LinkError> {
        let (mut send, recv) = self.connection.open_bi().await.map_err(|e| self.error(e))?;
        frame::write(&mut send, &begin).await?;
        Ok(VoiceUpload {
            id,
            send,
            recv,
            link: self.clone(),
            bytes: 0,
            hash: Default::default(),
        })
    }

    /// Pick a voice turn's reply up again from event `next`.
    pub async fn voice_resume(&self, id: RequestId, next: u32) -> Result<VoiceReplies, LinkError> {
        let (mut send, recv) = self.connection.open_bi().await.map_err(|e| self.error(e))?;
        frame::write(&mut send, &ClientFrame::Resume { id, next })
            .await
            .map_err(|e| self.error(e))?;
        send.finish().map_err(|e| self.error(e))?;
        Ok(VoiceReplies {
            link: self.clone(),
            recv,
        })
    }

    pub async fn cancel(&self, id: RequestId) -> Result<bool, LinkError> {
        match self.request(&ClientFrame::Cancel { id }).await? {
            ServerFrame::CancelAck { found, .. } => Ok(found),
            other => Err(LinkError::Connection(format!("unexpected {other:?}"))),
        }
    }

    /// The route currently carrying traffic.
    pub fn route(&self) -> Route {
        self.connection
            .paths()
            .iter()
            .find(|path| path.is_selected())
            .map_or(Route::Unknown, |path| match path.remote_addr() {
                TransportAddr::Relay(_) => Route::Relay,
                TransportAddr::Ip(_) => Route::Direct,
                _ => Route::Unknown,
            })
    }

    /// Wait for the desktop to close the connection; returns its refusal.
    pub async fn closed(&self) -> Option<Refusal> {
        match self.connection.closed().await {
            ConnectionError::ApplicationClosed(close) => {
                refusal_from_code(close.error_code.into_inner())
            }
            _ => None,
        }
    }

    pub fn close(&self) {
        self.connection.close(VarInt::from_u32(CLOSE_OK), b"bye");
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn a_stalled_recogniser_falls_back_instead_of_waiting_for_capacity() {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        assert!(feed_recogniser(&sender, vec![1, 2]));
        assert!(!feed_recogniser(&sender, vec![3, 4]));
        assert_eq!(receiver.try_recv().unwrap(), vec![1, 2]);
        drop(receiver);
        assert!(!feed_recogniser(&sender, vec![5, 6]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_closed_desktop_reuses_the_address_port_immediately() {
        let dir = std::env::temp_dir().join(format!(
            "notdot-port-{}",
            crate::protocol::RequestId::random().0
        ));
        let net = NetConfig {
            relays: None,
            direct: true,
            insecure_test_relay: false,
            relay_roots: vec![],
        };
        let key = SecretKey::generate();
        let mut expected = None;
        let phone = Phone::bind(None, &net).await.unwrap();
        let mut paired_addr = None;
        for _round in 0..12 {
            let desktop = Desktop::bind_with(
                Some(key.clone()),
                &net,
                crate::service::system_clock(),
                DesktopOptions {
                    state_dir: Some(dir.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let sockets = desktop.endpoint.bound_sockets();
            let mut ports: Vec<_> = sockets.iter().map(|s| (s.is_ipv4(), s.port())).collect();
            ports.sort();
            if let Some(expected) = &expected {
                assert_eq!(
                    &ports, expected,
                    "every advertised address must still reach the desktop after close returns"
                );
            }
            expected = Some(ports);
            desktop.set_profile_epoch("fixture", 1);
            if paired_addr.is_none() {
                let mut qr = desktop
                    .create_offer(
                        crate::pairing::ProfileRef {
                            id: "fixture".into(),
                            epoch: 1,
                        },
                        crate::pairing::DeviceProfile::Owner,
                        crate::pairing::OFFER_TTL_MS,
                    )
                    .unwrap();
                // Prefer IPv6 loopback: the old code changed precisely this
                // advertised port after the first close/rebind.
                qr.direct = vec![
                    sockets
                        .iter()
                        .find(|s| s.is_ipv6())
                        .map(|s| {
                            std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, s.port()))
                        })
                        .unwrap_or_else(|| {
                            std::net::SocketAddr::from((
                                std::net::Ipv4Addr::LOCALHOST,
                                sockets[0].port(),
                            ))
                        }),
                ];
                let addr = desktop_addr(&qr).unwrap();
                let pairing = phone
                    .pair(&qr, addr.clone(), "Synthetic phone")
                    .await
                    .unwrap();
                desktop.approve(&desktop.pending()[0]).unwrap();
                assert!(matches!(
                    pairing.outcome().await.unwrap(),
                    crate::protocol::PairFrame::Approved { .. }
                ));
                paired_addr = Some(addr);
            }
            let link = tokio::time::timeout(
                Duration::from_secs(5),
                phone.connect(paired_addr.clone().unwrap()),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(matches!(
                link.call(
                    crate::protocol::RequestId::random(),
                    crate::protocol::Op::Ping {},
                    None
                )
                .await
                .unwrap(),
                crate::protocol::ServerFrame::Done { .. }
            ));
            // Keep the authenticated connection open across desktop close.
            // A late observer must not retain transport sockets through the
            // live connection registry after shutdown.
            let observer = desktop.state.clone();
            tokio::time::timeout(Duration::from_secs(5), desktop.close())
                .await
                .unwrap();
            assert!(observer.live.lock().unwrap().is_empty());
            drop(observer);
        }
        phone.close().await;
        std::fs::remove_dir_all(dir).unwrap();
    }
}

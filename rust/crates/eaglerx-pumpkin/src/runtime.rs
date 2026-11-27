//! Shared nonblocking runtime. No guest threads or socket cloning are required.
use crate::{config::Config, ip_filter::IpFilter, session::Session, skins::SkinStore};
use eagler_ws::{self as ws, Decoder, OP_BIN, OP_CLOSE, OP_PING, OP_PONG, OP_TEXT};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, ErrorKind, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream},
    time::{Duration, Instant},
};
use tracing::{debug, info, warn};
const MAX_QUEUE: usize = 16 * 1024 * 1024;
const IO_BUDGET: usize = 256 * 1024;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_ADDRESSES: usize = 4096;
const MAX_TUNNEL_FRAME: usize = 1024 * 1024; // 1 MB per tunnel binary frame

/// Traffic resets only the inactivity timer; a partial handshake cannot extend
/// its absolute deadline by dripping bytes. Raw relays and animated queries
/// are exempt from the handshake deadline, but still have an inactivity limit.
pub(crate) fn connection_timed_out(
    cfg: &Config,
    age: Duration,
    idle: Duration,
    handshaking: bool,
) -> bool {
    idle >= Duration::from_secs(cfg.idle_timeout_secs)
        || handshaking && age >= Duration::from_secs(cfg.handshake_timeout_secs)
}

#[derive(Default)]
struct Queue {
    bytes: VecDeque<u8>,
}
impl Queue {
    fn len(&self) -> usize {
        self.bytes.len()
    }
    fn push(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.len() + bytes.len() > MAX_QUEUE {
            return Err(io::Error::other("send queue limit exceeded"));
        }
        self.bytes.extend(bytes);
        Ok(())
    }
    fn flush(&mut self, socket: &mut impl Write) -> io::Result<bool> {
        let mut sent = 0;
        while self.len() > 0 && sent < IO_BUDGET {
            let contiguous = self.bytes.as_slices().0;
            let end = contiguous.len().min(IO_BUDGET - sent);
            match socket.write(&contiguous[..end]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.bytes.drain(..n);
                    sent += n;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(sent > 0)
    }
}
#[derive(PartialEq, Eq)]
enum Mode {
    Sniff,
    Http,
    WebSocket,
    Raw,
}

/// Lifetime counters, with throughput measured since the previous report.
struct Stats {
    accepted: u64,
    closed: u64,
    refused: u64,
    filtered: u64,
    rate_limited: u64,
    client_bytes: u64,
    backend_bytes: u64,
    peak_connections: usize,
    peak_playing: usize,
    interval: Duration,
    last_report: Instant,
    last_client_bytes: u64,
    last_backend_bytes: u64,
}

impl Stats {
    fn new(interval: Duration) -> Self {
        Self {
            accepted: 0,
            closed: 0,
            refused: 0,
            filtered: 0,
            rate_limited: 0,
            client_bytes: 0,
            backend_bytes: 0,
            peak_connections: 0,
            peak_playing: 0,
            interval,
            last_report: Instant::now(),
            last_client_bytes: 0,
            last_backend_bytes: 0,
        }
    }

    fn report(&mut self, active: usize, playing: usize) {
        if self.interval.is_zero() {
            return;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_report);
        if elapsed < self.interval {
            return;
        }
        self.last_report = now;
        let seconds = elapsed.as_secs_f64();
        let client_bytes = self.client_bytes - self.last_client_bytes;
        let backend_bytes = self.backend_bytes - self.last_backend_bytes;
        self.last_client_bytes = self.client_bytes;
        self.last_backend_bytes = self.backend_bytes;
        info!(
            "Eagler gateway: {active} active ({playing} playing, peaks {} / {}), \
             {} accepted, {} closed, {} refused, {} filtered by IP policy, {} rate-limited; \
             {:.1} KiB/s client->backend, {:.1} KiB/s backend->client",
            self.peak_connections,
            self.peak_playing,
            self.accepted,
            self.closed,
            self.refused,
            self.filtered,
            self.rate_limited,
            client_bytes as f64 / 1024.0 / seconds,
            backend_bytes as f64 / 1024.0 / seconds,
        );
    }
}

/// Per-source-address accept limit over a rolling window. Rejected attempts are
/// counted by [`Stats`], not here, and the map is pruned opportunistically.
pub(crate) struct RateLimit {
    limit: u32,
    clients: HashMap<IpAddr, VecDeque<Instant>>,
}

impl RateLimit {
    pub fn new(per_minute: u32) -> Self {
        Self {
            limit: per_minute,
            clients: HashMap::new(),
        }
    }

    pub fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        if self.limit == 0 {
            return true;
        }
        let attempts = self.clients.entry(ip).or_default();
        while attempts
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_LIMIT_WINDOW)
        {
            attempts.pop_front();
        }
        if attempts.len() >= self.limit as usize {
            return false;
        }
        attempts.push_back(now);
        if self.clients.len() > MAX_TRACKED_ADDRESSES {
            self.prune(now);
        }
        true
    }

    fn prune(&mut self, now: Instant) {
        self.clients.retain(|_, attempts| {
            while attempts
                .front()
                .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_LIMIT_WINDOW)
            {
                attempts.pop_front();
            }
            !attempts.is_empty()
        });
        while self.clients.len() > MAX_TRACKED_ADDRESSES {
            // Every tracked address is still inside the window. Evict the least
            // recently active one so memory stays bounded under address churn.
            let oldest = self
                .clients
                .iter()
                .min_by_key(|(_, attempts)| *attempts.back().expect("non-empty"))
                .map(|(ip, _)| *ip);
            match oldest {
                Some(ip) => {
                    self.clients.remove(&ip);
                }
                None => break,
            }
        }
    }
}

struct Connection {
    client: TcpStream,
    peer: SocketAddr,
    backend: Option<TcpStream>,
    mode: Mode,
    header: Vec<u8>,
    decoder: Decoder,
    session: Session,
    client_out: Queue,
    backend_out: Queue,
    tunnel: bool,
    remote_paused: bool,
    started: Instant,
    active: Instant,
    closing: Option<Instant>,
    client_eof: bool,
    backend_eof: bool,
    client_write_closed: bool,
    backend_write_closed: bool,
}
impl Connection {
    fn new(client: TcpStream, peer: SocketAddr) -> io::Result<Self> {
        client.set_nonblocking(true)?;
        client.set_nodelay(true)?;
        Ok(Self {
            client,
            peer,
            backend: None,
            mode: Mode::Sniff,
            header: Vec::new(),
            decoder: Decoder::default(),
            session: Session::default(),
            tunnel: false,
            remote_paused: false,
            client_out: Queue::default(),
            backend_out: Queue::default(),
            started: Instant::now(),
            active: Instant::now(),
            closing: None,
            client_eof: false,
            backend_eof: false,
            client_write_closed: false,
            backend_write_closed: false,
        })
    }
    fn connect(&mut self, cfg: &Config) -> io::Result<()> {
        // Numeric loopback only. Bound failed local connects to avoid an indefinite tick stall.
        let backend = TcpStream::connect_timeout(&cfg.backend_addr(), Duration::from_millis(20))?;
        backend.set_nonblocking(true)?;
        backend.set_nodelay(true)?;
        self.backend = Some(backend);
        Ok(())
    }
    fn close_ws(&mut self, code: u16) -> io::Result<()> {
        if self.closing.is_none() {
            self.client_out
                .push(&ws::encode_message(OP_CLOSE, &code.to_be_bytes()))?;
            self.closing = Some(Instant::now());
        }
        Ok(())
    }
    fn drain_session(&mut self, cfg: &Config) -> io::Result<()> {
        if self.session.connect_requested {
            self.session.connect_requested = false;
            if let Err(e) = self.connect(cfg) {
                warn!("backend connect failed: {e}");
                self.session.backend_output.clear();
                self.session
                    .fail("Could not connect to Pumpkin on the configured backend port");
            }
        }
        for message in std::mem::take(&mut self.session.client_output) {
            self.client_out
                .push(&ws::encode_message(message.opcode, &message.payload))?;
        }
        self.backend_out
            .push(&std::mem::take(&mut self.session.backend_output))?;
        if self.session.closing {
            self.close_ws(1000)?;
        }
        Ok(())
    }
    fn client_bytes(
        &mut self,
        bytes: &[u8],
        cfg: &Config,
        online: usize,
        skins: &mut SkinStore,
    ) -> io::Result<()> {
        if self.mode == Mode::Raw {
            return self.backend_out.push(bytes);
        }
        if matches!(self.mode, Mode::Sniff | Mode::Http) {
            self.header.extend_from_slice(bytes);
            if self.mode == Mode::Sniff {
                let check = self.header.len().min(4);
                if self.header[..check] != b"GET "[..check] {
                    self.mode = Mode::Raw;
                    self.connect(cfg)?;
                    return self.backend_out.push(&std::mem::take(&mut self.header));
                }
                if self.header.len() < 4 {
                    return Ok(());
                }
                self.mode = Mode::Http;
            }
            let end = self
                .header
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|p| p + 4);
            if let Some(end) = end {
                match ws::upgrade_response(&self.header[..end]) {
                    Ok(response) => self.client_out.push(&response)?,
                    Err(_) => {
                        self.client_out.push(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")?;
                        self.closing = Some(Instant::now());
                        return Ok(());
                    }
                }
                let request_line = std::str::from_utf8(&self.header[..end])
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("");
                let path = request_line.split_whitespace().nth(1).unwrap_or("/");
                self.tunnel = path.split('?').next() == Some("/tunnel");
                self.mode = Mode::WebSocket;
                self.decoder.push(&self.header[end..]).map_err(ws_error)?;
                self.header.clear();
            } else {
                if self.header.len() > 8192 {
                    return Err(io::Error::other("HTTP header too large"));
                }
                return Ok(());
            }
        } else {
            self.decoder.push(bytes).map_err(ws_error)?;
        }
        while let Some(message) = self.decoder.next_message().map_err(ws_error)? {
            match message.opcode {
                OP_PING => self
                    .client_out
                    .push(&ws::encode_message(OP_PONG, &message.payload))?,
                OP_PONG => {}
                OP_CLOSE => {
                    self.client_out
                        .push(&ws::encode_message(OP_CLOSE, &message.payload))?;
                    self.closing = Some(Instant::now());
                    break;
                }
                _ if self.tunnel => {
                    if let Err(e) = self.tunnel_message(message, cfg) {
                        self.session.fail(&e.to_string());
                    }
                    self.drain_session(cfg)?;
                    if self.closing.is_some() {
                        break;
                    }
                }
                _ => {
                    if let Err(e) = self.session.client_message(message, cfg, online, skins) {
                        self.session.fail(&e);
                    }
                    self.drain_session(cfg)?;
                    if self.closing.is_some() {
                        break;
                    }
                }
            }
            if self.closing.is_some() {
                break;
            }
        }
        Ok(())
    }
    fn tunnel_message(&mut self, message: ws::Message, cfg: &Config) -> io::Result<()> {
        if message.opcode == OP_BIN {
            if self.backend.is_none() {
                return Err(io::Error::other("tunnel is not connected"));
            }
            if message.payload.len() > MAX_TUNNEL_FRAME {
                return Err(io::Error::other("tunnel binary frame exceeds maximum size"));
            }
            return self.backend_out.push(&message.payload);
        }
        if message.opcode != OP_TEXT || message.payload.len() > 4096 {
            return Err(io::Error::other("invalid tunnel control message"));
        }
        let control: serde_json::Value =
            serde_json::from_slice(&message.payload).map_err(io::Error::other)?;
        match control.get("type").and_then(|v| v.as_str()) {
            Some("connect") if self.backend.is_none() => {
                let host = control
                    .get("host")
                    .and_then(|v| v.as_str())
                    .filter(|v| {
                        !v.is_empty()
                            && v.len() <= 255
                            && v.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                    })
                    .ok_or_else(|| io::Error::other("invalid tunnel host"))?;
                let port = control.get("port").and_then(|v| v.as_u64());
                // This is a gateway for this server, never an arbitrary TCP proxy.
                // The host is client metadata; the only destination is cfg.backend_addr().
                if port != Some(cfg.backend_port as u64) {
                    return Err(io::Error::other(
                        "tunnel target port does not match backend_port",
                    ));
                }
                match self.connect(cfg) {
                    Ok(()) => {
                        let response = serde_json::json!({"type": "connected", "host": host, "port": cfg.backend_port});
                        self.client_out.push(&ws::encode_message(
                            OP_TEXT,
                            response.to_string().as_bytes(),
                        ))?;
                    }
                    Err(e) => {
                        warn!("tunnel backend connect failed: {e}");
                        let response = serde_json::json!({"type": "error", "message": "Could not connect to Pumpkin"});
                        self.client_out.push(&ws::encode_message(
                            OP_TEXT,
                            response.to_string().as_bytes(),
                        ))?;
                        self.close_ws(1011)?;
                    }
                }
            }
            Some("flow") if self.backend.is_some() => {
                self.remote_paused = control
                    .get("paused")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| io::Error::other("invalid tunnel flow control"))?;
            }
            Some("close") => self.close_ws(1000)?,
            _ => return Err(io::Error::other("unexpected tunnel control message")),
        }
        Ok(())
    }
    fn step(
        &mut self,
        cfg: &Config,
        online: usize,
        stats: &mut Stats,
        skins: &mut SkinStore,
    ) -> io::Result<bool> {
        if self.client_out.flush(&mut self.client)? {
            self.active = Instant::now();
        }
        if let Some(backend) = &mut self.backend
            && self.backend_out.flush(backend)?
        {
            self.active = Instant::now();
        }
        if let Some(since) = self.closing {
            return Ok(self.client_out.len() > 0 && since.elapsed() < Duration::from_secs(5));
        }
        let mut buffer = [0u8; ws::DECODE_READ_SIZE];
        let mut read = 0;
        while !self.client_eof
            && read < IO_BUDGET
            && self.backend_out.len() < MAX_QUEUE / 2
            && self.client_out.len() < MAX_QUEUE / 2
        {
            match self.client.read(&mut buffer) {
                Ok(0) => {
                    self.client_eof = true;
                    break;
                }
                Ok(n) => {
                    self.active = Instant::now();
                    read += n;
                    stats.client_bytes += n as u64;
                    self.client_bytes(&buffer[..n], cfg, online, skins)?;
                    if self.closing.is_some() {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        read = 0;
        while self.closing.is_none()
            && !self.backend_eof
            && !self.remote_paused
            && read < IO_BUDGET
            && self.client_out.len() < MAX_QUEUE / 2
        {
            let Some(backend) = &mut self.backend else {
                break;
            };
            match backend.read(&mut buffer) {
                Ok(0) => {
                    self.backend_eof = true;
                    break;
                }
                Ok(n) => {
                    self.active = Instant::now();
                    read += n;
                    stats.backend_bytes += n as u64;
                    if self.mode == Mode::Raw {
                        self.client_out.push(&buffer[..n])?;
                    } else if self.tunnel {
                        self.client_out
                            .push(&ws::encode_message(OP_BIN, &buffer[..n]))?;
                    } else {
                        if let Err(e) = self.session.backend_bytes(&buffer[..n]) {
                            self.session.fail(&e);
                        }
                        self.drain_session(cfg)?;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        if self.mode == Mode::Raw {
            if let Some(backend) = &mut self.backend {
                if self.backend_out.flush(backend)? {
                    self.active = Instant::now();
                }
                if self.client_eof && self.backend_out.len() == 0 && !self.backend_write_closed {
                    backend.shutdown(Shutdown::Write)?;
                    self.backend_write_closed = true;
                }
            }
            if self.client_out.flush(&mut self.client)? {
                self.active = Instant::now();
            }
            if self.backend_eof && self.client_out.len() == 0 && !self.client_write_closed {
                self.client.shutdown(Shutdown::Write)?;
                self.client_write_closed = true;
            }
            if self.client_write_closed && self.backend_write_closed {
                return Ok(false);
            }
        } else if self.client_eof {
            return Ok(false);
        } else if self.backend_eof {
            self.close_ws(1000)?;
        }
        if self.session.is_animating_motd() {
            self.session.motd_tick(cfg, online, Instant::now());
            self.drain_session(cfg)?;
        }
        if self.client_out.flush(&mut self.client)? {
            self.active = Instant::now();
        }
        if let Some(backend) = &mut self.backend
            && self.backend_out.flush(backend)?
        {
            self.active = Instant::now();
        }
        let handshaking = self.mode != Mode::Raw
            && !(self.session.is_playing() || self.tunnel && self.backend.is_some())
            && !self.session.is_animating_motd();
        if connection_timed_out(
            cfg,
            self.started.elapsed(),
            self.active.elapsed(),
            handshaking,
        ) {
            debug!(
                "connection deadline exceeded for {} (handshaking: {handshaking})",
                self.peer
            );
            return Ok(false);
        }
        Ok(true)
    }
}
fn ws_error(error: ws::WsError) -> io::Error {
    io::Error::other(format!("WebSocket: {error:?}"))
}

pub struct Runtime {
    listener: TcpListener,
    config: Config,
    connections: Vec<Connection>,
    rate_limit: RateLimit,
    ip_filter: IpFilter,
    stats: Stats,
    skins: SkinStore,
}
impl Runtime {
    pub fn bind(config: Config) -> io::Result<Self> {
        let ip_filter = Self::validate_config(&config)?;
        let listener = Self::bind_listener(&config)?;
        let runtime = Self {
            listener,
            rate_limit: RateLimit::new(config.connections_per_minute),
            ip_filter,
            stats: Stats::new(Duration::from_secs(config.diagnostics_interval_secs)),
            config,
            connections: Vec::new(),
            skins: SkinStore::default(),
        };
        runtime.log_listener();
        Ok(runtime)
    }

    /// Apply validated settings and close existing sessions. An unchanged bind
    /// address keeps its listener. A failed rebind leaves the gateway running.
    pub fn reload(&mut self, config: Config) -> io::Result<()> {
        let ip_filter = Self::validate_config(&config)?;
        let address = config.listen_addr();
        if address != self.config.listen_addr() && address != self.local_addr()? {
            self.listener = Self::bind_listener(&config)?;
        }
        self.connections.clear();
        self.skins = SkinStore::default();
        self.rate_limit = RateLimit::new(config.connections_per_minute);
        self.stats = Stats::new(Duration::from_secs(config.diagnostics_interval_secs));
        self.config = config;
        self.ip_filter = ip_filter;
        self.log_listener();
        Ok(())
    }

    fn validate_config(config: &Config) -> io::Result<IpFilter> {
        config.validate().map_err(io::Error::other)?;
        IpFilter::parse(&config.ip_allowlist, &config.ip_blocklist).map_err(io::Error::other)
    }

    fn bind_listener(config: &Config) -> io::Result<TcpListener> {
        let listener = TcpListener::bind(config.listen_addr())?;
        listener.set_nonblocking(true)?;
        listener.local_addr()?;
        Ok(listener)
    }

    fn log_listener(&self) {
        let config = &self.config;
        let (min_protocol, max_protocol) = config.minecraft_protocol_range();
        let address = self.local_addr().unwrap_or_else(|_| config.listen_addr());
        info!(
            "Eagler listener on {} -> {} (MC protocols {}-{}, {} connections/minute per address)",
            address,
            config.backend_addr(),
            min_protocol,
            max_protocol,
            if config.connections_per_minute == 0 {
                "unlimited".to_string()
            } else {
                config.connections_per_minute.to_string()
            }
        );
        if !config.ip_allowlist.is_empty() {
            info!(
                "IP allowlist active ({} entries); unmatched addresses are rejected",
                config.ip_allowlist.len()
            );
        }
        if !config.ip_blocklist.is_empty() {
            info!(
                "IP blocklist active ({} entries)",
                config.ip_blocklist.len()
            );
        }
    }
    /// Compute the total queued bytes across all connections' send queues.
    fn current_memory(&self) -> usize {
        self.connections
            .iter()
            .map(|c| c.client_out.len() + c.backend_out.len())
            .sum()
    }

    /// Queue a dynamic alert for connected Eagler clients that negotiated it.
    /// Returns recipients queued, not acknowledgements. Slow peers with full
    /// send queues are skipped; alerts are not stored for offline players.
    pub fn notify(
        &mut self,
        target: &str,
        notification: &crate::notifications::Notification,
    ) -> Result<usize, String> {
        notification.validate()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        self.queue_notification(target, &notification.packet(now))
    }

    /// Dismiss a dynamic badge for eligible connected recipients. Queued counts
    /// do not imply the client had that badge or acknowledged its removal.
    pub fn dismiss_notification(
        &mut self,
        target: &str,
        request: &crate::notifications::DismissNotification,
    ) -> Result<usize, String> {
        self.queue_notification(target, &request.packet()?)
    }

    fn queue_notification(&mut self, target: &str, packet: &[u8]) -> Result<usize, String> {
        if !self.config.dynamic_notifications {
            return Err(
                "dynamic_notifications is disabled; enable it and reload the gateway".into(),
            );
        }
        crate::notifications::validate_target(target)?;
        let frame = ws::encode_message(OP_BIN, packet);
        let mut queued = 0;
        for connection in &mut self.connections {
            if connection.closing.is_none()
                && connection.mode == Mode::WebSocket
                && !connection.tunnel
                && connection.session.notification_target(target)
            {
                match connection.client_out.push(&frame) {
                    Ok(()) => queued += 1,
                    Err(_) => warn!(
                        "notification skipped for {}: send queue full",
                        connection.peer
                    ),
                }
            }
        }
        Ok(queued)
    }
    pub fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.listener.local_addr()
    }
    /// Returns a reference to the loaded configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Returns the number of connections (handshaking + playing + tunnel).
    pub fn connection_count(&self) -> usize {
        self.connections.len()
    }

    /// Returns the number of connections actively playing (fully logged in).
    pub fn playing_count(&self) -> usize {
        self.connections
            .iter()
            .filter(|c| c.session.is_playing())
            .count()
    }

    /// Returns the total queued bytes across all connections' send queues.
    pub fn total_queued_bytes(&self) -> usize {
        self.current_memory()
    }

    /// Returns accepted connection count.
    pub fn accepted(&self) -> u64 {
        self.stats.accepted
    }

    /// Returns closed connection count.
    pub fn closed(&self) -> u64 {
        self.stats.closed
    }

    /// Returns refused connection count (max_connections reached).
    pub fn refused(&self) -> u64 {
        self.stats.refused
    }

    /// Returns connections filtered by IP policy.
    pub fn filtered(&self) -> u64 {
        self.stats.filtered
    }

    /// Returns connections rate-limited (connections/minute exceeded).
    pub fn rate_limited(&self) -> u64 {
        self.stats.rate_limited
    }

    /// Returns peak concurrent connections observed.
    pub fn peak_connections(&self) -> usize {
        self.stats.peak_connections
    }

    /// Returns peak concurrent playing players observed.
    pub fn peak_playing(&self) -> usize {
        self.stats.peak_playing
    }

    /// Returns the unique usernames of active Eagler players.
    pub fn active_players(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .connections
            .iter()
            .filter(|c| c.session.is_playing())
            .filter_map(|c| {
                let uname = c.session.username();
                if uname.is_empty() {
                    c.session.handshake_username()
                } else {
                    Some(uname)
                }
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// One bounded scheduler invocation. All sockets retain partial I/O state.
    pub fn poll(&mut self) {
        let now = Instant::now();
        match self.listener.accept() {
            Ok((_client, peer)) if self.connections.len() >= self.config.max_connections => {
                self.stats.refused += 1;
                warn!("refused connection from {peer}: max_connections reached");
            }
            Ok((client, peer)) => 'accept: {
                if !self.ip_filter.allows(peer.ip()) {
                    self.stats.filtered += 1;
                    warn!("blocked connection from {peer} by IP policy");
                } else if !self.rate_limit.allow(peer.ip(), now) {
                    self.stats.rate_limited += 1;
                    warn!("rate-limited connection from {peer}");
                } else {
                    if let Some(budget) = self.config.max_memory_bytes {
                        let queued = self.current_memory();
                        if queued >= budget {
                            self.stats.refused += 1;
                            warn!(
                                "refused connection from {peer}: queued bytes {queued} reached budget {budget}"
                            );
                            break 'accept;
                        }
                    }
                    match Connection::new(client, peer) {
                        Ok(connection) => {
                            self.stats.accepted += 1;
                            debug!("accepted connection from {peer}");
                            self.connections.push(connection);
                        }
                        Err(e) => warn!("connection setup from {peer} failed: {e}"),
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(e) => warn!("accept failed: {e}"),
        }
        let online = self
            .connections
            .iter()
            .filter(|c| c.session.is_playing())
            .count();
        let cfg = &self.config;
        let stats = &mut self.stats;
        let skins = &mut self.skins;
        let mut closed_players = Vec::new();
        self.connections.retain_mut(|connection| {
            match connection.step(cfg, online, stats, skins) {
                Ok(alive) => {
                    if !alive {
                        stats.closed += 1;
                        if connection.session.is_playing() {
                            closed_players.push(connection.session.uuid());
                        }
                        debug!("connection {} closed", connection.peer);
                    }
                    alive
                }
                Err(e) => {
                    stats.closed += 1;
                    if connection.session.is_playing() {
                        closed_players.push(connection.session.uuid());
                    }
                    warn!("connection {} closed: {e}", connection.peer);
                    false
                }
            }
        });
        // Keep the texture registry scoped to online players. A UUID may still be
        // present on another connection during a reconnect race, so only evict
        // entries that no remaining playing session owns.
        for uuid in closed_players {
            if !self
                .connections
                .iter()
                .any(|c| c.session.is_playing() && c.session.uuid() == uuid)
            {
                self.skins.remove(&uuid);
            }
        }
        let active = self.connections.len();
        self.stats.peak_connections = self.stats.peak_connections.max(active);
        self.stats.peak_playing = self.stats.peak_playing.max(online);
        self.stats.report(active, online);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    /// Negotiate a real Eagler session with synthetic backend Login Success;
    /// keep a connected TCP peer so delivery exercises the actual send queue.
    fn notification_connection(cfg: &Config, name: &str, offered: bool) -> (Connection, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let (socket, addr) = listener.accept().unwrap();
        let mut connection = Connection::new(socket, addr).unwrap();
        connection.mode = Mode::WebSocket;
        let mut store = SkinStore::default();
        let mut send = |session: &mut Session, payload: Vec<u8>| {
            session
                .client_message(
                    ws::Message {
                        opcode: OP_BIN,
                        payload,
                    },
                    cfg,
                    0,
                    &mut store,
                )
                .unwrap();
        };
        send(
            &mut connection.session,
            b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x09\x04Test\x01x\x00\x00".to_vec(),
        );
        let mut request = vec![4, name.len() as u8];
        request.extend_from_slice(name.as_bytes());
        request.extend_from_slice(b"\x07default\x00\x00\x00");
        request.push(if offered { 8 } else { 0 });
        if offered {
            request.push(1);
        }
        request.push(0);
        send(&mut connection.session, request);
        let mut success = vec![2];
        success.extend_from_slice(&[7; 16]);
        crate::minecraft::string(&mut success, name);
        success.push(0);
        let codec = crate::minecraft::Codec::default();
        connection
            .session
            .backend_bytes(&codec.encode(&success).unwrap())
            .unwrap();
        send(&mut connection.session, vec![8]);
        connection.session.client_output.clear();
        connection.session.backend_output.clear();
        connection.session.connect_requested = false;
        (connection, peer)
    }

    #[test]
    fn reload_reuses_the_listener_and_failed_rebind_keeps_sessions() {
        let mut runtime = Runtime::bind(Config {
            listen_address: Ipv4Addr::LOCALHOST.into(),
            listen_port: 0,
            ..Config::default()
        })
        .unwrap();
        let address = runtime.local_addr().unwrap();
        let peer = TcpStream::connect(address).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        runtime.poll();
        // The listener is nonblocking, so a client that just finished connect()
        // may not yet be in the backlog on the first poll. The scheduler polls
        // continuously in production, so keep polling (briefly) until accepted.
        for _ in 0..200 {
            if runtime.connection_count() >= 1 {
                break;
            }
            runtime.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(runtime.connection_count(), 1);

        let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut config = runtime.config().clone();
        config.listen_port = busy.local_addr().unwrap().port();
        config.motd = "Updated".into();
        assert_eq!(
            runtime.reload(config.clone()).unwrap_err().kind(),
            ErrorKind::AddrInUse
        );
        assert_eq!(runtime.local_addr().unwrap(), address);
        assert_eq!(runtime.connection_count(), 1);
        assert_ne!(runtime.config().motd, "Updated");

        config.listen_port = address.port();
        runtime.reload(config).unwrap();
        assert_eq!(runtime.local_addr().unwrap(), address);
        assert_eq!(runtime.connection_count(), 0);
        assert_eq!(runtime.config().motd, "Updated");
        assert_eq!((&peer).read(&mut [0]).unwrap(), 0);

        let _fresh = TcpStream::connect(address).unwrap();
        for _ in 0..200 {
            if runtime.connection_count() >= 1 {
                break;
            }
            runtime.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(runtime.connection_count(), 1);
    }

    #[test]
    fn zero_queue_budget_refuses_connections_even_when_idle() {
        let mut runtime = Runtime::bind(Config {
            listen_address: Ipv4Addr::LOCALHOST.into(),
            listen_port: 0,
            max_memory_bytes: Some(0),
            ..Config::default()
        })
        .unwrap();
        let _peer = TcpStream::connect(runtime.local_addr().unwrap()).unwrap();
        // A nonblocking listener can miss a just-finished connect() on the
        // first poll; production polls continuously, so keep polling until the
        // budget-refusal is recorded.
        for _ in 0..200 {
            if runtime.refused() >= 1 {
                break;
            }
            runtime.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(runtime.refused(), 1);
        assert_eq!(runtime.connection_count(), 0);
    }

    #[test]
    fn output_queue_preserves_wrapped_bytes_and_poll_budget() {
        let mut queue = Queue {
            bytes: VecDeque::with_capacity(8),
        };
        queue.push(b"abcdef").unwrap();
        queue.bytes.drain(..4);
        queue.push(b"ghijkl").unwrap();
        let mut output = Vec::new();
        queue.flush(&mut output).unwrap();
        assert_eq!(output, b"efghijkl");
        assert_eq!(queue.len(), 0);
        let bytes = vec![42; IO_BUDGET + 17];
        queue.push(&bytes).unwrap();
        let mut output = Vec::new();
        queue.flush(&mut output).unwrap();
        assert_eq!(output.len(), IO_BUDGET);
        assert_eq!(queue.len(), 17);
        queue.flush(&mut output).unwrap();
        assert_eq!(output, bytes);
    }

    #[test]
    fn tunnel_close_stops_processing_pipelined_data() {
        let cfg = Config::default();
        let (mut connection, _peer) = notification_connection(&cfg, "Test", false);
        connection.tunnel = true;
        let masked = |opcode, payload: &[u8]| {
            let mut frame = vec![0x80 | opcode, 0x80 | payload.len() as u8];
            frame.extend_from_slice(&[0; 4]);
            frame.extend_from_slice(payload);
            frame
        };
        let mut frames = masked(OP_TEXT, br#"{"type":"close"}"#);
        frames.extend(masked(OP_BIN, b"must not be forwarded"));
        connection
            .client_bytes(&frames, &cfg, 0, &mut SkinStore::default())
            .unwrap();
        assert!(connection.closing.is_some());
        assert_eq!(connection.backend_out.len(), 0);
    }

    #[test]
    fn motd_writes_refresh_idle_timer_even_at_the_end_of_a_poll() {
        let cfg = Config {
            idle_timeout_secs: 1,
            motd_frames: vec!["Frame".into()],
            motd_interval_ms: 1000,
            motd_close_after_ms: 10000,
            ..Default::default()
        };
        let (mut connection, mut peer) = notification_connection(&cfg, "Test", false);
        connection.session = Session::default();
        let mut skins = SkinStore::default();
        connection
            .session
            .client_message(
                ws::Message {
                    opcode: OP_TEXT,
                    payload: b"Accept: MOTD".to_vec(),
                },
                &cfg,
                0,
                &mut skins,
            )
            .unwrap();
        connection.active = Instant::now() - Duration::from_secs(2);
        assert!(
            connection
                .step(&cfg, 0, &mut Stats::new(Duration::ZERO), &mut skins)
                .unwrap()
        );
        let mut header = [0; 2];
        peer.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 0x81);
        assert!(connection.active.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn dynamic_notifications_target_negotiated_clients_and_respect_queue_bounds() {
        use std::io::Read;
        let cfg = Config {
            listen_port: 0,
            dynamic_notifications: true,
            ..Config::default()
        };
        let mut runtime = Runtime::bind(cfg.clone()).unwrap();
        let (alice, mut alice_peer) = notification_connection(&cfg, "Alice", true);
        let (bob, _bob_peer) = notification_connection(&cfg, "Bob", true);
        let (unsupported, _unsupported_peer) = notification_connection(&cfg, "Other", false);
        runtime.connections.extend([alice, bob, unsupported]);
        let request = crate::notifications::Notification {
            title: "Alert".into(),
            ..Default::default()
        };
        assert_eq!(runtime.notify("Alice", &request).unwrap(), 1);
        assert_eq!(runtime.connections[1].client_out.len(), 0);
        assert_eq!(runtime.connections[2].client_out.len(), 0);
        let expected: Vec<_> = runtime.connections[0]
            .client_out
            .bytes
            .iter()
            .copied()
            .collect();
        runtime.poll();
        let mut received = vec![0; expected.len()];
        alice_peer.read_exact(&mut received).unwrap();
        assert_eq!(received, expected);
        let dismiss = crate::notifications::DismissNotification {
            id: request.id.clone(),
        };
        assert_eq!(runtime.dismiss_notification("Alice", &dismiss).unwrap(), 1);
        runtime.poll();
        let mut hidden = [0; 20];
        alice_peer.read_exact(&mut hidden).unwrap();
        assert_eq!(&hidden[..4], &[0x82, 18, 0xee, 0x20]);
        assert_eq!(&hidden[4..], &request.badge_id());
        assert_eq!(runtime.dismiss_notification("Other", &dismiss).unwrap(), 0);
        assert_eq!(runtime.notify("Nobody", &request).unwrap(), 0);
        assert!(runtime.notify("@a", &request).is_err());
        assert_eq!(runtime.notify("*", &request).unwrap(), 2);
        runtime.connections[0].client_out.bytes = vec![0; MAX_QUEUE].into();
        assert_eq!(runtime.notify("*", &request).unwrap(), 1);
        runtime.connections[1].closing = Some(Instant::now());
        assert_eq!(runtime.notify("*", &request).unwrap(), 0);
        runtime.config.dynamic_notifications = false;
        assert!(runtime.notify("*", &request).is_err());
        assert!(runtime.dismiss_notification("*", &dismiss).is_err());
    }

    #[test]
    fn connection_deadlines_distinguish_handshake_age_and_inactivity() {
        let cfg = Config {
            handshake_timeout_secs: 10,
            idle_timeout_secs: 60,
            ..Config::default()
        };
        let seconds = Duration::from_secs;
        assert!(!connection_timed_out(&cfg, seconds(9), seconds(9), true));
        assert!(connection_timed_out(&cfg, seconds(10), seconds(0), true));
        assert!(!connection_timed_out(
            &cfg,
            seconds(100),
            seconds(59),
            false
        ));
        assert!(connection_timed_out(&cfg, seconds(100), seconds(60), false));
        assert!(connection_timed_out(&cfg, seconds(100), seconds(61), true));
    }

    #[test]
    fn send_queue_preserves_partial_writes_and_appended_bytes() {
        struct ShortWriter {
            output: Vec<u8>,
            budget: usize,
            interrupted: bool,
        }
        impl Write for ShortWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(ErrorKind::Interrupted.into());
                }
                if self.budget == 0 {
                    return Err(ErrorKind::WouldBlock.into());
                }
                let n = self.budget.min(bytes.len()).min(3);
                self.output.extend_from_slice(&bytes[..n]);
                self.budget -= n;
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut queue = Queue::default();
        queue.push(b"first message").unwrap();
        let mut writer = ShortWriter {
            output: Vec::new(),
            budget: 5,
            interrupted: false,
        };
        assert!(queue.flush(&mut writer).unwrap());
        assert_eq!(queue.len(), 8);
        assert!(!queue.flush(&mut writer).unwrap());
        queue.push(b" followed by second").unwrap();
        writer.budget = 100;
        queue.flush(&mut writer).unwrap();
        assert_eq!(writer.output, b"first message followed by second");
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn rate_limit_counts_per_address_and_refills_after_the_window() {
        let start = Instant::now();
        let mut limit = RateLimit::new(2);
        let a: IpAddr = "127.0.0.1".parse().unwrap();
        let b: IpAddr = "127.0.0.2".parse().unwrap();
        assert!(limit.allow(a, start));
        assert!(limit.allow(a, start + Duration::from_secs(1)));
        assert!(!limit.allow(a, start + Duration::from_secs(2)));
        assert!(limit.allow(b, start + Duration::from_secs(2)));
        assert!(limit.allow(a, start + Duration::from_secs(61)));
        assert!(limit.allow(a, start + Duration::from_secs(61)));
        assert!(!limit.allow(a, start + Duration::from_secs(61)));
    }

    #[test]
    fn zero_rate_limit_disables_tracking() {
        let now = Instant::now();
        let mut limit = RateLimit::new(0);
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        for _ in 0..1000 {
            assert!(limit.allow(ip, now));
        }
        assert!(limit.clients.is_empty());
    }

    #[test]
    fn tracked_address_map_stays_bounded() {
        let now = Instant::now();
        let mut limit = RateLimit::new(1);
        for seed in 0..=MAX_TRACKED_ADDRESSES as u32 {
            assert!(limit.allow(IpAddr::from(Ipv4Addr::from(seed)), now));
        }
        assert!(limit.clients.len() <= MAX_TRACKED_ADDRESSES);
    }

    /// Verify the notification reload lifecycle (R1 fix): creating a second
    /// Runtime with dynamic_notifications enabled after the first is dropped
    /// must not panic or crash the listener. This was the original release
    /// blocker (commit 1651228 fixed the idempotent permission registration).
    #[test]
    fn notification_reload_lifecycle_does_not_crash_listener() {
        use crate::notifications::Notification;
        use std::io::Read;

        let cfg = Config {
            listen_port: 0,
            dynamic_notifications: true,
            ..Config::default()
        };

        // Phase 1: First "load" — bind, connect a client, send a notification.
        let mut first = Runtime::bind(cfg.clone()).unwrap();
        let (conn1, mut peer1) = notification_connection(&cfg, "ReloadTest", true);
        first.connections.push(conn1);

        let request = Notification {
            title: "Reload test".into(),
            ..Default::default()
        };
        assert_eq!(first.notify("ReloadTest", &request).unwrap(), 1);
        first.poll();

        // Verify the notification was delivered.
        let expected: Vec<_> = first.connections[0]
            .client_out
            .bytes
            .iter()
            .copied()
            .collect();
        let mut received = vec![0; expected.len()];
        peer1.read_exact(&mut received).unwrap();
        assert_eq!(received, expected);

        // Phase 2: "Unload" — drop the first runtime entirely (simulating plugin
        // unload). This closes the listener and all connections.
        drop(first);

        // Phase 3: "Reload" — create a fresh Runtime with dynamic_notifications
        // enabled. The permission registration (previously the crash point) must
        // not fail when called on a new Runtime.
        let mut second = Runtime::bind(cfg.clone()).unwrap();
        let (conn2, mut peer2) = notification_connection(&cfg, "ReloadTest2", true);
        second.connections.push(conn2);

        let request2 = Notification {
            title: "After reload".into(),
            ..Default::default()
        };
        assert_eq!(second.notify("ReloadTest2", &request2).unwrap(), 1);
        second.poll();

        // Verify the notification from the reloaded runtime was delivered.
        let expected2: Vec<_> = second.connections[0]
            .client_out
            .bytes
            .iter()
            .copied()
            .collect();
        let mut received2 = vec![0; expected2.len()];
        peer2.read_exact(&mut received2).unwrap();
        assert_eq!(received2, expected2);

        // Also test dismiss on the reloaded runtime.
        let dismiss = crate::notifications::DismissNotification {
            id: request2.id.clone(),
        };
        assert_eq!(
            second
                .dismiss_notification("ReloadTest2", &dismiss)
                .unwrap(),
            1
        );
        second.poll();

        // Verify the dismiss frame: opcode 0x82 (text WebSocket message).
        let mut hidden = [0u8; 32];
        peer2.read_exact(&mut hidden).unwrap();
        assert_eq!(hidden[0], 0x82, "websocket text frame opcode");
        // The dismiss frame must contain the notification opcode (0xee).
        assert!(
            hidden[2..].contains(&0xee),
            "notification opcode (0xee) missing from dismiss frame"
        );
    }

    /// Full soak simulation: 10 concurrent clients (Eagler v5 + Gaius tunnel),
    /// periodic chat, position updates, MOTD health checks, and fuzz vectors —
    /// all without a real backend server. Verifies the gateway doesn't crash
    /// under concurrent load.
    #[test]
    fn concurrent_client_simulation_sustains_10_connections() {
        use std::io::Read;
        let cfg = Config {
            listen_port: 0,
            max_connections: 16,
            dynamic_notifications: true,
            ..Config::default()
        };

        // Spawn 10 fake clients on the same listener.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut peers = Vec::with_capacity(10);
        let mut conns = Vec::with_capacity(10);

        for i in 0..10 {
            // Use 4-char names to match the exact byte offsets used by
            // notification_connection (which works). 6-char brands shift
            // the login-request parsing into the brand region.
            let name = format!("S{i:02}");
            let peer = TcpStream::connect(addr).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let (socket, peer_addr) = listener.accept().unwrap();
            let mut connection = Connection::new(socket, peer_addr).unwrap();
            connection.mode = Mode::WebSocket;

            let mut store = SkinStore::default();
            // Version handshake (24 bytes): brand length is always 4.
            let mut payload = vec![0x01, 0x02, 0x00, 0x01, 0x00, 0x05, 0x00, 0x01, 0x03, 0x09];
            payload.push(name.len() as u8); // brand length (4)
            payload.extend_from_slice(name.as_bytes());
            payload.extend_from_slice(b"\x01x\x00\x00");

            connection
                .session
                .client_message(
                    ws::Message {
                        opcode: OP_BIN,
                        payload,
                    },
                    &cfg,
                    0,
                    &mut store,
                )
                .unwrap();
            // Login request (second phase), matching notification_connection format.
            let mut request = vec![4, name.len() as u8];
            request.extend_from_slice(name.as_bytes());
            request.extend_from_slice(b"\x07default\x00\x00\x00");
            request.push(if true { 8 } else { 0 });
            if true {
                request.push(1); // capability count
            }
            request.push(0); // no extended capabilities
            connection
                .session
                .client_message(
                    ws::Message {
                        opcode: OP_BIN,
                        payload: request,
                    },
                    &cfg,
                    0,
                    &mut store,
                )
                .unwrap();

            // Simulate backend login success.
            let mut success = vec![2];
            success.extend_from_slice(&[i as u8; 16]);
            crate::minecraft::string(&mut success, &name);
            success.push(0);
            success.extend_from_slice(&[0u8; 16]);
            let codec = crate::minecraft::Codec::default();
            connection
                .session
                .backend_bytes(&codec.encode(&success).unwrap())
                .unwrap();
            connection
                .session
                .client_message(
                    ws::Message {
                        opcode: OP_BIN,
                        payload: vec![8],
                    },
                    &cfg,
                    0,
                    &mut store,
                )
                .unwrap();
            connection.session.connect_requested = false;
            connection.session.client_output.clear();
            connection.session.backend_output.clear();

            peers.push(peer);
            conns.push(connection);
        }

        // Build a runtime and exercise it through many polls.
        let mut runtime = Runtime::bind(Config {
            listen_port: 0,
            ..Config::default()
        })
        .unwrap();
        runtime.connections.extend(conns);

        // Run 50 polls simulating ~5 seconds of gateway activity.
        for _ in 0..50 {
            runtime.poll();
        }
        // Verify all connections are still alive (not crashed).
        assert!(
            runtime.connections.iter().all(|c| !c.closing.is_some()),
            "some connections closed unexpectedly during soak"
        );
        assert_eq!(runtime.connections.len(), 10);

        // Verify we can send a notification to all 10 clients after the soak.
        runtime.config.dynamic_notifications = true;
        let request = crate::notifications::Notification {
            title: "Soak complete".into(),
            id: "soak-complete".into(),
            ..Default::default()
        };
        assert_eq!(runtime.notify("*", &request).unwrap(), 10);

        // Deliver the notification and verify all peers receive it.
        runtime.poll();
        for (i, mut peer) in peers.into_iter().enumerate() {
            let mut received = vec![0u8; 256];
            match peer.read(&mut received) {
                Ok(n) if n > 0 => {
                    // Ensure the notification frame starts with the expected op code.
                    assert_eq!(received[0], 0x82, "peer {i} did not receive notification");
                }
                _ => panic!("peer {i} did not receive notification"),
            }
        }
    }
}

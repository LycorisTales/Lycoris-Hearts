//! Data Feed: a read-only progress stream for apps on this device.
//!
//! While switched on, the game listens on 127.0.0.1 (or, set to Local Network,
//! on every address of this machine) at the first free port of [`PORTS`] and
//! answers plain HTTP:
//!
//! - `GET /feed`: a Server-Sent Events stream. `hello` names the game, then
//!   `state` carries the whole progress state (or `null` once no game is
//!   loaded) and `change` only the parts that changed since the last message.
//! - `GET /` and other plain file names: a web page placed in an `app`
//!   folder beside the game. Only simple names with a known extension are
//!   served.
//!
//! Nothing a client sends changes the game. Requests must name this machine
//! as their host (on the local network, by any IPv4 address), which keeps web
//! pages elsewhere from reading the feed through a renamed address, and a
//! browser must not mark them as sent by another site. On the local network
//! only devices with a local address are answered. The simulation builds a state only while a feed
//! client is connected, at the live-state cadence.

use lycoris_engine::{personal::PERSONAL_COUNT, session::PlaybackSession};
use serde_json::{Map, Value, json};
use std::{
    borrow::Cow,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// The ports tried in order; each running copy of the game takes the next
/// free one, so a client can probe the range for every copy.
pub const PORTS: RangeInclusive<u16> = 47100..=47109;
/// Bumped when a message's meaning changes.
pub const PROTOCOL: u32 = 1;
const RECORD_BYTES: usize = 0x84;
const MAX_FEED_CLIENTS: usize = 8;
const MAX_CONNECTIONS: usize = 32;
const REQUEST_LIMIT: usize = 8 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const KEEPALIVE: Duration = Duration::from_secs(15);
const FILE_LIMIT: u64 = 16 * 1024 * 1024;

/// Progress facts at one live-state publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedState {
    pub flags: Vec<u32>,
    pub values: Vec<u32>,
    pub party: [u16; 5],
    pub current_character: u16,
    pub map: Option<u32>,
    pub clock: i32,
    /// Each character's first 0x84 record bytes, by character number.
    pub records: Vec<[u8; RECORD_BYTES]>,
    /// Each character's current map and routine (schedule list), by number.
    pub person_maps: Vec<u16>,
    pub routines: Vec<u16>,
    /// The current character's items: item, quantity, flags.
    pub inventory: Vec<[u16; 3]>,
    /// Characters drawn on the current map: number, x, z (world units,
    /// rounded) and 1 for a field enemy (placed by the map's encounter groups,
    /// gone once beaten), else 0.
    pub actors: Vec<[i32; 4]>,
    /// The displayed map's landscape groups as the field holds them now, in
    /// file order: flags (bit 0x8000 off), origin x, origin z.
    pub landscape: Vec<[i32; 3]>,
    /// The battle's fighters in pool order, empty outside battle: character,
    /// enemy variant, team, HP, max HP and a mark (1 the controlled
    /// character, 2 their target).
    pub battle: Vec<[i32; 6]>,
    /// The field camera's screen-right and forward axes on the ground, each
    /// as `x, z` of a unit vector times 1000; `None` before a camera frame.
    pub camera: Option<[i32; 4]>,
}

impl FeedState {
    pub fn from_session(session: &PlaybackSession) -> Option<Self> {
        let world = session.world();
        let seed = world.session_seed.as_ref()?;
        let state = &seed.state;
        let current_character = state.config.current_character();
        let records = (0..PERSONAL_COUNT as u32)
            .map(|number| {
                state
                    .people
                    .get(number)
                    .map_or([0; RECORD_BYTES], |record| *record.prefix())
            })
            .collect();
        let mut person_maps = vec![0; PERSONAL_COUNT];
        let mut routines = vec![0; PERSONAL_COUNT];
        for person in &world.persons.people {
            let number = usize::from(person.number);
            if number < PERSONAL_COUNT {
                person_maps[number] = person.map;
                routines[number] = person.list;
            }
        }
        let inventory = state
            .people
            .get(u32::from(current_character))
            .map(|record| {
                let items = &record.inventory;
                items
                    .first
                    .iter()
                    .chain(items.second.iter())
                    .filter(|entry| entry.item() != 0)
                    .map(|entry| {
                        [
                            entry.item(),
                            u16::from(entry.quantity()),
                            u16::from(entry.flags()),
                        ]
                    })
                    .collect()
            })
            .unwrap_or_default();
        let fighters =
            || {
                world.battle.characters.iter().filter(|fighter| {
                    !fighter.effect && !fighter.delete_requested && !fighter.escaped
                })
            };
        let target = fighters()
            .find(|fighter| fighter.controlled_hero)
            .and_then(|hero| hero.target);
        let battle = if world.battle.runtime.is_some() {
            fighters()
                .map(|fighter| {
                    let mark = if fighter.controlled_hero {
                        1
                    } else if Some(fighter.actor) == target {
                        2
                    } else {
                        0
                    };
                    // A fighter whose stats the battle has not set up yet
                    // shows the HP that setup will give it.
                    let (hp, hp_max) = if fighter.hp_writable {
                        (fighter.hp, fighter.hp_max)
                    } else {
                        world
                            .battle
                            .tables
                            .as_ref()
                            .and_then(|tables| {
                                let person = state.people.get(fighter.order.character);
                                lycoris_engine::combat::parameters::BattleParameters::initialize(
                                    fighter.order,
                                    person,
                                    tables,
                                )
                                .ok()
                            })
                            .map_or((fighter.hp, fighter.hp_max), |parameters| {
                                (parameters.hp(), parameters.hp_max())
                            })
                    };
                    [
                        i32::try_from(fighter.order.character).unwrap_or(0),
                        i32::from(fighter.order.flags.enemy_variant()),
                        i32::from(fighter.team),
                        i32::try_from(hp).unwrap_or(i32::MAX),
                        i32::try_from(hp_max).unwrap_or(i32::MAX),
                        mark,
                    ]
                })
                .collect()
        } else {
            Vec::new()
        };
        let encounter = |number: u16, packed: u32| {
            world
                .chara_put
                .iter()
                .any(|row| row.character == number && u32::from(row.variant) == packed & 0xff)
        };
        let actors = world
            .actors
            .iter()
            // Drawn with a model of their own: characters, not invisible
            // interaction spots, script-only actors or the copies a talk
            // draws for its close-up.
            .filter(|actor| {
                actor.number != 0
                    && actor.clone_of.is_none()
                    && actor.render.drawn(actor.data_attached)
            })
            .map(|actor| {
                let position = actor.placement.position;
                [
                    actor.number as i32,
                    position.x.round() as i32,
                    position.z.round() as i32,
                    i32::from(encounter(actor.number as u16, actor.packed)),
                ]
            })
            .collect();
        let landscape = world
            .map
            .displayed
            .and_then(|map| {
                world
                    .map
                    .landscape_runtimes
                    .values()
                    .find(|runtime| runtime.resource.map == map)
            })
            .map(|runtime| {
                runtime
                    .groups
                    .iter()
                    .map(|group| {
                        [
                            i32::from(group.flags),
                            group.origin[0].round() as i32,
                            group.origin[2].round() as i32,
                        ]
                    })
                    .collect()
            })
            .unwrap_or_default();
        let camera = world.camera_system.frame.and_then(|frame| {
            let ground = |column: usize| {
                let [x, z] = [frame.world[0][column], frame.world[2][column]];
                let length = x.hypot(z);
                (length > 1e-3).then(|| {
                    [
                        (x / length * 1000.0).round() as i32,
                        (z / length * 1000.0).round() as i32,
                    ]
                })
            };
            let [right, forward] = [ground(0)?, ground(2)?];
            Some([right[0], right[1], forward[0], forward[1]])
        });
        let interpreter = session.interpreter();
        Some(Self {
            flags: interpreter.flags.words().to_vec(),
            values: interpreter.values.global.to_vec(),
            party: state.config.party(),
            current_character,
            map: world.map.displayed,
            clock: world.map.world_clock.current(),
            records,
            person_maps,
            routines,
            inventory,
            actors,
            landscape,
            battle,
            camera,
        })
    }

    /// Every field, as `state` sends it.
    pub fn to_json(&self) -> Value {
        json!({
            "flags": self.flags,
            "values": self.values,
            "party": self.party,
            "current_character": self.current_character,
            "map": self.map,
            "clock": self.clock,
            "records": self.records.iter().map(|record| hex(record)).collect::<Vec<_>>(),
            "person_maps": self.person_maps,
            "routines": self.routines,
            "inventory": self.inventory,
            "actors": self.actors,
            "landscape": self.landscape,
            "battle": self.battle,
            "camera": self.camera,
        })
    }

    /// Only what differs from `before`: changed list entries keyed by their
    /// index, other fields whole. `None` when nothing changed.
    pub fn changes_since(&self, before: &Self) -> Option<Value> {
        let mut changes = Map::new();
        list_changes(&mut changes, "flags", &before.flags, &self.flags, |v| {
            json!(v)
        });
        list_changes(&mut changes, "values", &before.values, &self.values, |v| {
            json!(v)
        });
        list_changes(
            &mut changes,
            "records",
            &before.records,
            &self.records,
            |record| json!(hex(record)),
        );
        list_changes(
            &mut changes,
            "person_maps",
            &before.person_maps,
            &self.person_maps,
            |v| json!(v),
        );
        list_changes(
            &mut changes,
            "routines",
            &before.routines,
            &self.routines,
            |v| json!(v),
        );
        if before.party != self.party {
            changes.insert("party".into(), json!(self.party));
        }
        if before.current_character != self.current_character {
            changes.insert("current_character".into(), json!(self.current_character));
        }
        if before.map != self.map {
            changes.insert("map".into(), json!(self.map));
        }
        if before.clock != self.clock {
            changes.insert("clock".into(), json!(self.clock));
        }
        if before.landscape != self.landscape {
            changes.insert("landscape".into(), json!(self.landscape));
        }
        if before.actors != self.actors {
            changes.insert("actors".into(), json!(self.actors));
        }
        if before.inventory != self.inventory {
            changes.insert("inventory".into(), json!(self.inventory));
        }
        if before.battle != self.battle {
            changes.insert("battle".into(), json!(self.battle));
        }
        if before.camera != self.camera {
            changes.insert("camera".into(), json!(self.camera));
        }
        (!changes.is_empty()).then_some(Value::Object(changes))
    }
}

fn list_changes<T: PartialEq>(
    changes: &mut Map<String, Value>,
    key: &str,
    before: &[T],
    after: &[T],
    value: impl Fn(&T) -> Value,
) {
    let changed: Map<String, Value> = after
        .iter()
        .enumerate()
        .filter(|(index, entry)| before.get(*index) != Some(entry))
        .map(|(index, entry)| (index.to_string(), value(entry)))
        .collect();
    if !changed.is_empty() {
        changes.insert(key.into(), Value::Object(changed));
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

// ---------------------------------------------------------------------------
// Publication from the simulation
// ---------------------------------------------------------------------------

/// Set while at least one feed client is connected.
static WANTED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Latest {
    generation: u64,
    state: Option<Arc<FeedState>>,
    /// The game was unloaded since the last state.
    cleared: bool,
}

#[derive(Default)]
struct Shared {
    latest: Mutex<Latest>,
    changed: Condvar,
    stop: AtomicBool,
    feed_clients: AtomicUsize,
    connections: AtomicUsize,
}

fn shared() -> &'static Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(Arc::default)
}

/// Called by the simulation at each live-state publication; does nothing
/// unless a feed client is connected.
pub fn publish(session: &PlaybackSession) {
    if !WANTED.load(Ordering::Relaxed) {
        return;
    }
    let Some(state) = FeedState::from_session(session) else {
        return;
    };
    let shared = shared();
    let Ok(mut latest) = shared.latest.lock() else {
        return;
    };
    if latest.state.as_deref() == Some(&state) && !latest.cleared {
        return;
    }
    latest.state = Some(Arc::new(state));
    latest.cleared = false;
    latest.generation += 1;
    shared.changed.notify_all();
}

/// The session ended: clients are told no game is loaded.
pub fn clear() {
    let shared = shared();
    let Ok(mut latest) = shared.latest.lock() else {
        return;
    };
    if latest.state.is_none() && latest.cleared {
        return;
    }
    latest.state = None;
    latest.cleared = true;
    latest.generation += 1;
    shared.changed.notify_all();
}

// ---------------------------------------------------------------------------
// The server
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedStatus {
    Off,
    Listening(u16),
    /// Switched on, but every port in [`PORTS`] is taken.
    NoFreePort,
}

struct Server {
    port: u16,
    network: bool,
    accept: JoinHandle<()>,
}

struct Control {
    server: Option<Server>,
    status: FeedStatus,
    forced: bool,
}

fn control() -> &'static Mutex<Control> {
    static CONTROL: OnceLock<Mutex<Control>> = OnceLock::new();
    CONTROL.get_or_init(|| {
        Mutex::new(Control {
            server: None,
            status: FeedStatus::Off,
            forced: false,
        })
    })
}

/// Keep the feed on for this launch whatever the setting says (the
/// `--data-feed` launch argument). Prints the address once listening.
pub fn force_on() {
    if let Ok(mut control) = control().lock() {
        control.forced = true;
    }
    configure(crate::config::DataFeedSetting::ThisDevice);
    if let FeedStatus::Listening(port) = status() {
        eprintln!("Data Feed: http://127.0.0.1:{port}/");
    }
}

/// Start or stop the feed to match the setting, restarting it when it moves
/// between this device and the local network.
pub fn configure(setting: crate::config::DataFeedSetting) {
    if cfg!(target_os = "ios") {
        return;
    }
    let Ok(mut control) = control().lock() else {
        return;
    };
    let on = setting.on() || control.forced;
    let network = setting.network();
    if control
        .server
        .as_ref()
        .is_some_and(|server| server.network != network)
        && let Some(server) = control.server.take()
    {
        stop(server);
    }
    match (on, control.server.is_some()) {
        (true, false) => match start(network) {
            Some(server) => {
                control.status = FeedStatus::Listening(server.port);
                control.server = Some(server);
            }
            None => control.status = FeedStatus::NoFreePort,
        },
        (false, true) => {
            if let Some(server) = control.server.take() {
                stop(server);
            }
            control.status = FeedStatus::Off;
        }
        (false, false) => control.status = FeedStatus::Off,
        (true, true) => {}
    }
}

#[must_use]
pub fn status() -> FeedStatus {
    control()
        .lock()
        .map_or(FeedStatus::Off, |control| control.status)
}

/// This machine's address on the local network, as another device there
/// would reach it.
#[must_use]
pub fn network_address() -> Option<Ipv4Addr> {
    lycoris_platform::network::local_network_addresses()
        .first()
        .copied()
}

fn start(network: bool) -> Option<Server> {
    let address = if network {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    let mut ports = PORTS;
    let (listener, port) = ports.find_map(|port| {
        TcpListener::bind((address, port))
            .ok()
            .map(|listener| (listener, port))
    })?;
    let shared = Arc::clone(shared());
    shared.stop.store(false, Ordering::SeqCst);
    let accept = thread::Builder::new()
        .name("data-feed".into())
        .spawn(move || accept_loop(&listener, &shared, port, network))
        .ok()?;
    Some(Server {
        port,
        network,
        accept,
    })
}

fn stop(server: Server) {
    let shared = shared();
    shared.stop.store(true, Ordering::SeqCst);
    if let Ok(_latest) = shared.latest.lock() {
        shared.changed.notify_all();
    }
    // Wakes the accept loop so it sees the stop.
    let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, server.port));
    let _ = server.accept.join();
}

fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>, port: u16, network: bool) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else {
            continue;
        };
        // Devices beyond the local network are dropped unanswered.
        if network && !stream.peer_addr().is_ok_and(|peer| peer_allowed(peer.ip())) {
            continue;
        }
        if shared.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            shared.connections.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let client = Arc::clone(shared);
        let spawned = thread::Builder::new()
            .name("data-feed-client".into())
            .spawn(move || {
                let _ = serve(stream, &client, port, network);
                client.connections.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            shared.connections.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// A parsed request line and the headers the server looks at.
#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub host: Option<String>,
    /// The browser's `Sec-Fetch-Site`: where the request came from.
    pub fetch_site: Option<String>,
    /// The browser's `Origin`: the page that sent it.
    pub origin: Option<String>,
}

#[must_use]
pub fn parse_request(head: &str) -> Option<Request> {
    let mut lines = head.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let method = parts.next()?.to_owned();
    let target = parts.next()?;
    let path = target.split(['?', '#']).next()?.to_owned();
    let headers: Vec<(&str, &str)> = lines.filter_map(|line| line.split_once(':')).collect();
    let header = |wanted: &str| {
        headers
            .iter()
            .find(|(name, _)| name.trim().eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.trim().to_ascii_lowercase())
    };
    Some(Request {
        method,
        path,
        host: header("host"),
        fetch_site: header("sec-fetch-site"),
        origin: header("origin"),
    })
}

/// Whether a browser sent the request from the feed's own page or an address
/// typed in, not from another site. Native apps send neither header.
#[must_use]
pub fn site_allowed(request: &Request) -> bool {
    let own_site = request
        .fetch_site
        .as_deref()
        .is_none_or(|site| site == "same-origin" || site == "none");
    let own_origin = request.origin.as_deref().is_none_or(|origin| {
        request
            .host
            .as_deref()
            .is_some_and(|host| origin == format!("http://{host}"))
    });
    own_site && own_origin
}

/// Whether a device may connect on the local network: this machine, or a
/// private or link-local address.
#[must_use]
pub fn peer_allowed(peer: std::net::IpAddr) -> bool {
    match peer {
        std::net::IpAddr::V4(address) => {
            address.is_loopback() || address.is_private() || address.is_link_local()
        }
        std::net::IpAddr::V6(address) => address.is_loopback(),
    }
}

/// Only requests addressed to this machine by name or number are answered; on
/// the local network, by any IPv4 address (a name could be pointed here by a
/// web page elsewhere, an address cannot).
#[must_use]
pub fn host_allowed(host: Option<&str>, port: u16, network: bool) -> bool {
    host.is_some_and(|host| {
        if host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}") {
            return true;
        }
        network
            && host
                .strip_suffix(&format!(":{port}"))
                .is_some_and(|address| address.parse::<Ipv4Addr>().is_ok())
    })
}

fn serve(mut stream: TcpStream, shared: &Shared, port: u16, network: bool) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut chunk)?;
        if read == 0 || head.len() + read > REQUEST_LIMIT {
            return Ok(());
        }
        head.extend_from_slice(&chunk[..read]);
    }
    if shared.stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    let Some(request) = parse_request(&String::from_utf8_lossy(&head)) else {
        return respond(&mut stream, "400 Bad Request", "text/plain", b"Bad request");
    };
    if !host_allowed(request.host.as_deref(), port, network) || !site_allowed(&request) {
        return respond(&mut stream, "403 Forbidden", "text/plain", b"Forbidden");
    }
    if request.method != "GET" {
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"Only GET is served",
        );
    }
    if request.path == "/feed" {
        return feed(stream, shared, port);
    }
    if let Some(name) = request.path.strip_prefix("/art/") {
        let art = crate::data_feed_art::ArtRequest::parse(name, |character| {
            latest_record(shared, character)
        })
        .and_then(crate::data_feed_art::picture);
        return match art {
            Some(body) if name.ends_with(".json") => {
                respond(&mut stream, "200 OK", "application/json", &body)
            }
            Some(png) => respond(&mut stream, "200 OK", "image/png", &png),
            None => respond(&mut stream, "404 Not Found", "text/plain", b"Not found"),
        };
    }
    let Some(relative) = page_relative(&request.path) else {
        return respond(&mut stream, "404 Not Found", "text/plain", b"Not found");
    };
    match page_body(&relative) {
        Some(body) => respond(&mut stream, "200 OK", content_type(&relative), &body),
        None => respond(&mut stream, "404 Not Found", "text/plain", b"Not found"),
    }
}

/// A character's record from the latest state.
fn latest_record(shared: &Shared, character: u16) -> Option<[u8; RECORD_BYTES]> {
    let latest = shared.latest.lock().ok()?;
    latest
        .state
        .as_ref()?
        .records
        .get(usize::from(character))
        .copied()
}

/// One write per response: separate small writes wait on the peer's delayed
/// acknowledgement.
fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> io::Result<()> {
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    stream.write_all(&response)?;
    stream.flush()
}

/// Decrements the feed client count however the stream ends.
struct FeedClient<'a>(&'a Shared);

impl<'a> FeedClient<'a> {
    fn join(shared: &'a Shared) -> Option<Self> {
        if shared.feed_clients.fetch_add(1, Ordering::SeqCst) >= MAX_FEED_CLIENTS {
            shared.feed_clients.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        WANTED.store(true, Ordering::Relaxed);
        Some(Self(shared))
    }
}

impl Drop for FeedClient<'_> {
    fn drop(&mut self) {
        if self.0.feed_clients.fetch_sub(1, Ordering::SeqCst) == 1 {
            WANTED.store(false, Ordering::Relaxed);
            // A later client must not start from a state that stopped
            // updating while nobody was connected.
            if let Ok(mut latest) = self.0.latest.lock() {
                latest.state = None;
                latest.cleared = false;
            }
        }
    }
}

fn feed(mut stream: TcpStream, shared: &Shared, port: u16) -> io::Result<()> {
    let Some(_client) = FeedClient::join(shared) else {
        return respond(
            &mut stream,
            "503 Service Unavailable",
            "text/plain",
            b"Busy",
        );
    };
    stream.set_read_timeout(None)?;
    stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
          Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n",
    )?;
    let hello = json!({
        "protocol": PROTOCOL,
        "app": "Lycoris Tales",
        "version": env!("CARGO_PKG_VERSION"),
        "port": port,
        "pid": std::process::id(),
        "day_ticks": lycoris_engine::world::clock::DAY_TICKS,
    });
    send(&mut stream, "hello", &hello)?;
    let mut seen_generation = 0;
    let mut sent: Option<Arc<FeedState>> = None;
    loop {
        let (generation, state, cleared) = {
            let latest = shared
                .latest
                .lock()
                .map_err(|_| io::Error::other("feed state poisoned"))?;
            let (latest, _) = shared
                .changed
                .wait_timeout_while(latest, KEEPALIVE, |latest| {
                    latest.generation == seen_generation && !shared.stop.load(Ordering::SeqCst)
                })
                .map_err(|_| io::Error::other("feed state poisoned"))?;
            (latest.generation, latest.state.clone(), latest.cleared)
        };
        if shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if generation == seen_generation {
            stream.write_all(b": keepalive\n\n")?;
            stream.flush()?;
            continue;
        }
        seen_generation = generation;
        match (&sent, &state) {
            (_, None) if cleared => send(&mut stream, "state", &Value::Null)?,
            (_, None) => continue,
            (None, Some(state)) => send(&mut stream, "state", &state.to_json())?,
            (Some(before), Some(state)) => {
                if let Some(changes) = state.changes_since(before) {
                    send(&mut stream, "change", &changes)?;
                }
            }
        }
        sent = state;
    }
}

fn send(stream: &mut TcpStream, event: &str, data: &Value) -> io::Result<()> {
    stream.write_all(format!("event: {event}\ndata: {data}\n\n").as_bytes())?;
    stream.flush()
}

// ---------------------------------------------------------------------------
// The page folder
// ---------------------------------------------------------------------------

const EXTENSIONS: [(&str, &str); 10] = [
    ("html", "text/html; charset=utf-8"),
    ("css", "text/css; charset=utf-8"),
    ("js", "text/javascript; charset=utf-8"),
    ("json", "application/json"),
    ("png", "image/png"),
    ("webp", "image/webp"),
    ("svg", "image/svg+xml"),
    ("woff2", "font/woff2"),
    ("ico", "image/x-icon"),
    ("txt", "text/plain; charset=utf-8"),
];

/// The file a request path names inside the page folder: `/` is
/// `index.html`; otherwise up to three segments of letters, digits, `-` and
/// `_`, the last with one known extension. Anything else is not served.
#[must_use]
pub fn page_relative(path: &str) -> Option<PathBuf> {
    let path = path.strip_prefix('/')?;
    if path.is_empty() {
        return Some(PathBuf::from("index.html"));
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() > 3 {
        return None;
    }
    let plain = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    };
    let (last, folders) = segments.split_last()?;
    let (stem, extension) = last.rsplit_once('.')?;
    let known = EXTENSIONS.iter().any(|(known, _)| *known == extension);
    (folders.iter().all(|folder| plain(folder)) && plain(stem) && known)
        .then(|| segments.iter().collect())
}

/// A page file's bytes, from the page folder if there is one.
fn page_body(relative: &Path) -> Option<Cow<'static, [u8]>> {
    read_file(&page_folder()?.join(relative)).map(Cow::Owned)
}

/// The page folder: `app` beside the game, when it holds an `index.html`.
fn page_folder() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let folder = std::env::current_exe().ok()?.parent()?.join("app");
        folder.join("index.html").is_file().then_some(folder)
    })
    .as_deref()
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    let metadata = std::fs::metadata(path).ok()?;
    (metadata.is_file() && metadata.len() <= FILE_LIMIT)
        .then(|| std::fs::read(path).ok())
        .flatten()
}

fn content_type(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|extension| extension.to_str());
    EXTENSIONS
        .iter()
        .find(|(known, _)| Some(*known) == extension)
        .map_or("application/octet-stream", |(_, kind)| kind)
}

#[cfg(test)]
#[path = "../tests/unit/data_feed/tests.rs"]
mod tests;

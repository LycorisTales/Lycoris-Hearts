//! The Linux source picker: the XDG desktop portal's FileChooser (GTK, KDE and
//! Steam Deck desktop mode each provide one), reached over the session bus
//! with only `std`. The portal shows the dialog; this file frames the few
//! D-Bus messages that asks for, and accepts the answer only from the
//! connection the bus names as the portal. A worker thread owns the
//! connection, so the UI polls, and dropping the picker closes the connection;
//! the portal watches its callers' bus names and closes their requests when one
//! disappears (no `Request.Close` is sent from here). Without a session bus or a portal
//! (Steam Deck game mode) the failure message of a dialog that picks the game
//! points to Recent or `--game-path`.
//!
//! A dialog can be attached to the game's window on X11 only (`x11_parent`).
//! On native Wayland the portal needs an xdg-foreign handle, which this file
//! does not obtain, so such a dialog has no parent and the desktop may place it
//! behind a fullscreen game.
use super::SourceKind;
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        linux::net::SocketAddrExt,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::MetadataExt,
            net::{SocketAddr, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

/// A larger message is a broken peer, not a file chooser answer.
const MAX_MESSAGE_BYTES: usize = 128 * 1024;
/// How long the handshake and the portal's immediate reply may take. The
/// dialog itself, which waits for the person, has no limit.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(25);
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const DBUS: &str = "org.freedesktop.DBus";
const MESSAGE_RETURN: u8 = 2;
const MESSAGE_ERROR: u8 = 3;
const MESSAGE_SIGNAL: u8 = 4;
const ALL_FILES: (&str, &[&str]) = ("All files", &["*"]);
/// `*.lycostate` in any case (see `dialog`).
const STATE_GLOB: &str = "*.[lL][yY][cC][oO][sS][tT][aA][tT][eE]";
/// Added to a missing-portal failure of a dialog that picks the game itself:
/// choosing a font or a save-state file has no such way around.
const GAME_PATH_HINT: &str = "use Recent or --game-path";
/// The window `SourcePicker::open` attaches dialogs to; see
/// `SourcePicker::set_parent_window`.
static PARENT_WINDOW: Mutex<String> = Mutex::new(String::new());

fn parent_window() -> String {
    PARENT_WINDOW
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// What one kind of picker asks the portal for.
struct Dialog {
    save: bool,
    directory: bool,
    title: &'static str,
    filters: &'static [(&'static str, &'static [&'static str])],
}

/// Filter globs are matched case-sensitively by the GTK portal backend (GTK
/// ignores case in `fnmatch` only on Windows), so `*.iso` would hide `GAME.ISO`
/// there. A bracket set per letter matches every case; other backends have not
/// been checked against it.
fn dialog(kind: SourceKind) -> Dialog {
    let open =
        |title: &'static str, filters: &'static [(&'static str, &'static [&'static str])]| Dialog {
            save: false,
            directory: false,
            title,
            filters,
        };
    match kind {
        SourceKind::Iso => open(
            "Open Lycoris Tales ISO",
            &[("ISO disc images", &["*.[iI][sS][oO]"])],
        ),
        SourceKind::Folder => Dialog {
            directory: true,
            ..open("Open extracted Lycoris Tales game folder", &[])
        },
        SourceKind::TitleSave => open(
            "Import extracted Lycoris Tales title payload",
            &[(
                "Extracted title payload",
                &["*.[bB][iI][nN]", "*.[dD][aA][tT]"],
            )],
        ),
        SourceKind::MessageFont => open(
            "Choose a message font",
            &[("Font files", &["*.[tT][tT][fF]", "*.[oO][tT][fF]"])],
        ),
        SourceKind::LycoStateSave => Dialog {
            save: true,
            ..open("Save Lycoris state", &[("Lycoris state", &[STATE_GLOB])])
        },
        SourceKind::LycoStateLoad => {
            open("Load Lycoris state", &[("Lycoris state", &[STATE_GLOB])])
        }
    }
}

pub struct SourcePicker {
    /// Shut down on drop, which wakes the worker and closes the dialog.
    stream: UnixStream,
    reply: Receiver<io::Result<Option<PathBuf>>>,
    /// The result has been handed out. Polling on then reports nothing, as it
    /// does on the other platforms, rather than a stopped worker.
    finished: bool,
}

impl SourcePicker {
    /// A dialog that belongs to the window last given to `set_parent_window`,
    /// or to none: the desktop may then place it anywhere, and over a
    /// fullscreen game that can be behind it.
    pub fn open(initial: &Path, kind: SourceKind) -> io::Result<Self> {
        Self::open_for_window(initial, kind, &parent_window())
    }

    /// The default parent of every later `open`, so callers need not carry it.
    /// A later call replaces it (a new window has a new id), and an empty one
    /// clears it. `open_for_window` names the parent for one dialog instead.
    #[allow(dead_code)] // called by the windowing layer
    pub fn set_parent_window(parent: String) {
        *PARENT_WINDOW.lock().unwrap_or_else(PoisonError::into_inner) = parent;
    }

    /// A dialog that belongs to the game's window, as the portal's
    /// `parent_window` string: `x11_parent(xid)` on X11, `wayland_parent(handle)`
    /// with an exported xdg-foreign handle on Wayland, or empty for none.
    pub fn open_for_window(
        initial: &Path,
        kind: SourceKind,
        parent_window: &str,
    ) -> io::Result<Self> {
        let hint = matches!(kind, SourceKind::Iso | SourceKind::Folder);
        let stream = connect().map_err(|error| complaint(error, hint))?;
        let worker = stream.try_clone()?;
        let dialog = dialog(kind);
        let parent = parent_window.to_owned();
        let initial = initial.to_owned();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let (sender, reply) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("source-picker-portal".into())
            .spawn(move || {
                // On a hung mount they block, so they run here and never on
                // the caller's (UI) thread.
                let (folder, name) = super::unix_start(&initial, home);
                let result = ask(worker, &dialog, &parent, &folder, &name);
                // Dropping the picker shuts the socket down under this thread,
                // so a write or read may fail (`BrokenPipe`, end of file) after
                // nobody is listening. That is the expected end of an abandoned
                // dialog; the closed channel makes this send fail, and it is
                // ignored on purpose.
                let _ = sender.send(result.map_err(|error| complaint(error, hint)));
            })?;
        Ok(Self {
            stream,
            reply,
            finished: false,
        })
    }

    /// `parent_window` for an X11 window: `x11:` and its id in hex.
    #[allow(dead_code)] // for the windowing layer, which supplies the id
    pub fn x11_parent(xid: u32) -> String {
        format!("x11:{xid:x}")
    }

    /// `parent_window` for a Wayland window, from an xdg-foreign export handle.
    #[allow(dead_code)] // for the windowing layer, which supplies the handle
    pub fn wayland_parent(handle: &str) -> String {
        format!("wayland:{handle}")
    }

    /// None means the dialog is still open; Ok(None) is an ordinary cancel.
    pub fn poll(&mut self) -> Option<io::Result<Option<PathBuf>>> {
        if self.finished {
            return None;
        }
        let result = match self.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(io::Error::other("source picker portal worker stopped"))
            }
        };
        self.finished = true;
        Some(result)
    }
}

impl Drop for SourcePicker {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// The same failure message the other platforms show. A refusal already worded
/// for the person (`AlreadyExists`, see `outcome`) is not a picker failure. A
/// missing bus or portal (`NotFound`) points a game-picking dialog (`hint`) to
/// the ways of starting a game without one.
fn complaint(error: io::Error, hint: bool) -> io::Error {
    if error.kind() == io::ErrorKind::AlreadyExists {
        return error;
    }
    let mut text = error.to_string();
    if hint && error.kind() == io::ErrorKind::NotFound {
        text = format!("{text}; {GAME_PATH_HINT}");
    }
    io::Error::other(super::failure_message(&text))
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "malformed D-Bus message")
}

/// One whole exchange: handshake, ask the portal, wait for its `Response`.
fn ask(
    stream: UnixStream,
    dialog: &Dialog,
    parent: &str,
    folder: &Path,
    name: &str,
) -> io::Result<Option<PathBuf>> {
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let mut bus = Bus { stream, serial: 0 };
    bus.authenticate()?;

    let hello = bus.call(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "Hello",
        "",
        &[],
    )?;
    let unique = loop {
        let message = bus.read_message()?;
        if message.reply_serial == Some(hello) {
            message.expect_return("the session bus refused the connection")?;
            break Reader::new(message.body()).string()?;
        }
    };

    // Watch the portal's name from before it is looked up, so that its leaving
    // at any later point is reported. A portal that dies with the dialog open
    // sends no `Response`, and the bus keeps this connection open, so the wait
    // below would otherwise never end.
    let mut watch = Writer::default();
    watch.string(&format!(
        "type='signal',sender='{DBUS}',interface='{DBUS}',\
         member='NameOwnerChanged',arg0='{PORTAL}'"
    ));
    bus.round_trip(
        DBUS,
        "/org/freedesktop/DBus",
        DBUS,
        "AddMatch",
        "s",
        &watch.buf,
    )?
    .expect_return("the session bus refused to watch the desktop portal")?;

    // Who the portal is, by the bus's own word. Only that connection may answer
    // the dialog: a signal sent straight to this one is delivered whatever the
    // match rule says, so without the check any program in the session could
    // pick the file.
    let owner = portal_owner(&mut bus)?;

    // The portal answers on a request path both sides can compute, so the
    // match goes in before the call and a fast answer cannot be missed. The
    // bus handles one connection's messages in order.
    let token = format!("lycoris{}", std::process::id());
    let expected = format!(
        "/org/freedesktop/portal/desktop/request/{}/{token}",
        unique.trim_start_matches(':').replace('.', "_")
    );
    let mut rule = Writer::default();
    rule.string(&format!(
        "type='signal',sender='{owner}',interface='org.freedesktop.portal.Request',\
         member='Response',path='{expected}'"
    ));
    let add_match = bus.call(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "AddMatch",
        "s",
        &rule.buf,
    )?;
    let open = bus.call(
        PORTAL,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
        if dialog.save { "SaveFile" } else { "OpenFile" },
        "ssa{sv}",
        &request_body(dialog, parent, &token, folder, name),
    )?;

    loop {
        let message = bus.read_message()?;
        match message.kind {
            MESSAGE_ERROR if message.reply_serial == Some(add_match) => {
                return Err(message.failure("the session bus refused the portal match"));
            }
            MESSAGE_ERROR if message.reply_serial == Some(open) => {
                return Err(message.failure("the desktop portal could not open the dialog"));
            }
            MESSAGE_RETURN if message.reply_serial == Some(open) => {
                // The match above listens on the path computed from the token.
                // A portal that answers elsewhere would never be heard, and the
                // wait below has no limit, so refuse it here.
                let handle = (message.signature == "o")
                    .then(|| Reader::new(message.body()).string())
                    .transpose()?;
                if handle.as_deref() != Some(expected.as_str()) {
                    return Err(io::Error::other(
                        "the desktop portal opened the dialog under an unexpected request path",
                    ));
                }
                // The dialog is up; from here the person sets the pace.
                bus.stream.set_read_timeout(None)?;
            }
            MESSAGE_SIGNAL
                if message.sender == owner
                    && message.path == expected
                    && message.member == "Response" =>
            {
                return outcome(&message, dialog.save);
            }
            // `NameOwnerChanged(name, old owner, new owner)`, from the bus
            // itself: the portal leaving ends the dialog without an answer.
            MESSAGE_SIGNAL
                if message.sender == DBUS
                    && message.member == "NameOwnerChanged"
                    && message.signature == "sss" =>
            {
                let mut body = Reader::new(message.body());
                body.string()?;
                if body.string()? == owner {
                    return Err(io::Error::other(
                        "the desktop portal stopped before the dialog was answered",
                    ));
                }
            }
            _ => {}
        }
    }
}

/// The unique name of the connection that owns the portal's name. A portal
/// the bus starts on demand has a name but no owner until it is started, so
/// that is asked for only when the lookup finds nobody: a portal started some
/// other way may have no service file for it.
fn portal_owner(bus: &mut Bus) -> io::Result<String> {
    const BUS: (&str, &str) = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
    let mut wanted = Writer::default();
    wanted.string(PORTAL);
    let lookup =
        |bus: &mut Bus| bus.round_trip(BUS.0, BUS.1, BUS.0, "GetNameOwner", "s", &wanted.buf);
    let mut reply = lookup(bus)?;
    if reply.kind == MESSAGE_ERROR && reply.error == "org.freedesktop.DBus.Error.NameHasNoOwner" {
        let mut start = Writer::default();
        start.string(PORTAL);
        start.u32(0);
        bus.round_trip(BUS.0, BUS.1, BUS.0, "StartServiceByName", "su", &start.buf)?
            .expect_return("the session bus could not start the desktop portal")?;
        reply = lookup(bus)?;
    }
    reply.expect_return("the session bus does not know the desktop portal")?;
    if reply.signature != "s" {
        return Err(bad());
    }
    Reader::new(reply.body()).string()
}

/// `Response(u response, a{sv} results)`: 0 chose, 1 cancelled, 2 anything else.
fn outcome(message: &Message, save: bool) -> io::Result<Option<PathBuf>> {
    if message.signature != "ua{sv}" {
        return Err(bad());
    }
    let (code, uris) = parse_response(message.body())?;
    match code {
        0 => {}
        1 => return Ok(None),
        other => {
            return Err(io::Error::other(format!(
                "the portal ended the file chooser (response {other})"
            )));
        }
    }
    let uri = uris
        .first()
        .ok_or_else(|| io::Error::other("the portal returned no selection"))?;
    let path = path_from_uri(uri)?;
    if !save {
        return Ok(Some(path));
    }
    let named = with_state_extension(path.clone());
    // The portal confirms an overwrite for the name that was typed, not for the
    // one this adds the extension to, so an existing file under the longer name
    // would be replaced without asking.
    if named != path && std::fs::symlink_metadata(&named).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} already exists; pick it in the dialog to replace it, or choose another name",
                named.file_name().unwrap_or_default().to_string_lossy()
            ),
        ));
    }
    Ok(Some(named))
}

fn parse_response(body: &[u8]) -> io::Result<(u32, Vec<String>)> {
    let mut reader = Reader::new(body);
    let code = reader.u32()?;
    let length = reader.u32()? as usize;
    reader.align(8)?;
    let end = reader.pos.checked_add(length).ok_or_else(bad)?;
    if end > body.len() {
        return Err(bad());
    }
    let mut uris = Vec::new();
    while reader.pos < end {
        reader.align(8)?;
        let key = reader.string()?;
        let signature = reader.signature()?;
        if key == "uris" && signature == b"as" {
            let length = reader.u32()? as usize;
            let strings_end = reader.pos.checked_add(length).ok_or_else(bad)?;
            if strings_end > end {
                return Err(bad());
            }
            while reader.pos < strings_end {
                uris.push(reader.string()?);
            }
            if reader.pos != strings_end {
                return Err(bad());
            }
        } else {
            reader.skip(&signature)?;
        }
    }
    if reader.pos != end {
        return Err(bad());
    }
    Ok((code, uris))
}

/// `file:///a%20b` is `/a b`. The bytes stay as sent, so a name that is not
/// UTF-8 still arrives intact.
fn path_from_uri(uri: &str) -> io::Result<PathBuf> {
    let rest = uri
        .strip_prefix("file://")
        .ok_or_else(|| io::Error::other("the portal returned a location that is not a file"))?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return Err(io::Error::other(
            "the portal returned a file on another host",
        ));
    }
    let bytes = percent_decode(path.as_bytes());
    // No file name holds a NUL byte, and any later call on such a path would
    // fail with a message about something else.
    if bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the portal returned a file name with a NUL byte",
        ));
    }
    Ok(PathBuf::from(OsString::from_vec(bytes)))
}

fn with_state_extension(path: PathBuf) -> PathBuf {
    const EXTENSION: &[u8] = b".lycostate";
    // The filter lists any case, so `SLOT.LYCOSTATE` is already named.
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= EXTENSION.len()
        && bytes[bytes.len() - EXTENSION.len()..].eq_ignore_ascii_case(EXTENSION)
    {
        return path;
    }
    let mut path = path.into_os_string();
    path.push(".lycostate");
    PathBuf::from(path)
}

fn percent_decode(text: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let escaped = (text[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                at += 3;
            }
            None => {
                bytes.push(text[at]);
                at += 1;
            }
        }
    }
    bytes
}

#[derive(Debug, PartialEq)]
enum BusAddress {
    Path(PathBuf),
    Abstract(Vec<u8>),
}

/// The session bus addresses to try: those in `DBUS_SESSION_BUS_ADDRESS`, then
/// the conventional socket in the runtime directory (a game launched from
/// Steam may not inherit the variable).
fn bus_addresses(session: Option<&str>, runtime: Option<PathBuf>, uid: u32) -> Vec<BusAddress> {
    let mut found = Vec::new();
    for entry in session.unwrap_or_default().split(';') {
        let Some(parameters) = entry.strip_prefix("unix:") else {
            continue;
        };
        for pair in parameters.split(',') {
            match pair.split_once('=') {
                Some(("path", value)) => found.push(BusAddress::Path(PathBuf::from(
                    OsString::from_vec(percent_decode(value.as_bytes())),
                ))),
                Some(("abstract", value)) => {
                    found.push(BusAddress::Abstract(percent_decode(value.as_bytes())));
                }
                _ => {}
            }
        }
    }
    let runtime = runtime.unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    let conventional = BusAddress::Path(runtime.join("bus"));
    if !found.contains(&conventional) {
        found.push(conventional);
    }
    found
}

fn connect() -> io::Result<UnixStream> {
    let uid = std::fs::metadata("/proc/self")?.uid();
    connect_to(bus_addresses(
        std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        uid,
    ))
}

/// The first of `addresses` that accepts a connection.
fn connect_to(addresses: Vec<BusAddress>) -> io::Result<UnixStream> {
    let mut last = io::Error::other("no address");
    for address in addresses {
        let stream = match address {
            BusAddress::Path(path) => UnixStream::connect(path),
            BusAddress::Abstract(name) => {
                SocketAddr::from_abstract_name(name).and_then(|a| UnixStream::connect_addr(&a))
            }
        };
        match stream {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("no session bus for the desktop portal: {last}"),
    ))
}

/// One connection to the session bus, past authentication.
struct Bus {
    stream: UnixStream,
    serial: u32,
}

impl Bus {
    /// `AUTH EXTERNAL` with the user id, the way every session bus expects.
    fn authenticate(&mut self) -> io::Result<()> {
        let uid = std::fs::metadata("/proc/self")?.uid().to_string();
        let hex: String = uid.bytes().map(|byte| format!("{byte:02x}")).collect();
        self.stream
            .write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while !line.ends_with(b"\n") {
            if line.len() > 512 {
                return Err(bad());
            }
            self.read_exact(&mut byte)?;
            line.push(byte[0]);
        }
        let line = String::from_utf8_lossy(&line);
        if !line.starts_with("OK ") {
            return Err(io::Error::other(format!(
                "the session bus refused authentication: {}",
                line.trim()
            )));
        }
        self.stream.write_all(b"BEGIN\r\n")
    }

    /// Sends a method call and returns its serial.
    fn call(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        body: &[u8],
    ) -> io::Result<u32> {
        self.serial += 1;
        let mut message = Writer::default();
        message.u8(b'l');
        message.u8(1); // method call; a reply is expected
        message.u8(0);
        message.u8(1); // protocol version
        message.u32(u32::try_from(body.len()).map_err(|_| bad())?);
        message.u32(self.serial);
        message.array(8, |fields| {
            fields.field(1, "o", path);
            fields.field(2, "s", interface);
            fields.field(3, "s", member);
            fields.field(6, "s", destination);
            if !signature.is_empty() {
                fields.align(8);
                fields.u8(8);
                fields.signature("g");
                fields.signature(signature);
            }
        });
        message.align(8);
        message.bytes(body);
        self.stream.write_all(&message.buf)?;
        Ok(self.serial)
    }

    /// Sends a method call and waits for its reply, which can be an error.
    fn round_trip(
        &mut self,
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        body: &[u8],
    ) -> io::Result<Message> {
        let serial = self.call(destination, path, interface, member, signature, body)?;
        loop {
            let message = self.read_message()?;
            if message.reply_serial == Some(serial) {
                return Ok(message);
            }
        }
    }

    fn read_exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        self.stream
            .read_exact(buffer)
            .map_err(|error| match error.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                    io::Error::other("the desktop portal did not answer")
                }
                io::ErrorKind::UnexpectedEof => {
                    io::Error::other("the session bus closed the connection")
                }
                _ => error,
            })
    }

    fn read_message(&mut self) -> io::Result<Message> {
        let mut fixed = [0u8; 16];
        self.read_exact(&mut fixed)?;
        if fixed[0] != b'l' {
            return Err(io::Error::other(
                "the session bus sent a big-endian message",
            ));
        }
        let word = |at: usize| {
            u32::from_le_bytes([fixed[at], fixed[at + 1], fixed[at + 2], fixed[at + 3]])
        };
        let (body_length, fields_length) = (word(4) as usize, word(12) as usize);
        let body_at = (16usize.saturating_add(fields_length).saturating_add(7)) & !7;
        let total = body_at.saturating_add(body_length);
        if total > MAX_MESSAGE_BYTES {
            return Err(io::Error::other(
                "the session bus sent an oversized message",
            ));
        }
        let mut data = vec![0u8; total];
        data[..16].copy_from_slice(&fixed);
        self.read_exact(&mut data[16..])?;
        Message::parse(data, fixed[1], fields_length, body_at)
    }
}

/// What the loop needs of an incoming message.
struct Message {
    kind: u8,
    reply_serial: Option<u32>,
    path: String,
    member: String,
    error: String,
    /// The connection the bus says sent it; senders cannot choose this.
    sender: String,
    signature: String,
    data: Vec<u8>,
    body_at: usize,
}

impl Message {
    fn parse(data: Vec<u8>, kind: u8, fields_length: usize, body_at: usize) -> io::Result<Self> {
        let mut message = Self {
            kind,
            reply_serial: None,
            path: String::new(),
            member: String::new(),
            error: String::new(),
            sender: String::new(),
            signature: String::new(),
            data: Vec::new(),
            body_at,
        };
        let end = 16 + fields_length;
        let mut reader = Reader::new(data.get(..end).ok_or_else(bad)?);
        reader.pos = 16;
        while reader.pos < end {
            reader.align(8)?;
            let code = reader.u8()?;
            let signature = reader.signature()?;
            match (code, signature.as_slice()) {
                (1, b"o") => message.path = reader.string()?,
                (3, b"s") => message.member = reader.string()?,
                (4, b"s") => message.error = reader.string()?,
                (5, b"u") => message.reply_serial = Some(reader.u32()?),
                (7, b"s") => message.sender = reader.string()?,
                (8, b"g") => {
                    message.signature =
                        String::from_utf8(reader.signature()?).map_err(|_| bad())?;
                }
                (_, other) => {
                    reader.skip(other)?;
                }
            }
        }
        message.data = data;
        Ok(message)
    }

    fn body(&self) -> &[u8] {
        self.data.get(self.body_at..).unwrap_or_default()
    }

    fn expect_return(&self, what: &str) -> io::Result<()> {
        if self.kind == MESSAGE_ERROR {
            Err(self.failure(what))
        } else {
            Ok(())
        }
    }

    /// An error reply as an `io::Error`: the portal being absent is the common
    /// case and gets its own words.
    fn failure(&self, what: &str) -> io::Error {
        if portal_missing(&self.error) {
            return io::Error::new(
                io::ErrorKind::NotFound,
                "no desktop portal is running on the session bus",
            );
        }
        let text = if self.signature.starts_with('s') {
            Reader::new(self.body()).string().unwrap_or_default()
        } else {
            String::new()
        };
        io::Error::other(format!("{what}: {} {text}", self.error))
    }
}

/// The bus has nobody to answer for the portal's name: not running, or (as in
/// Steam Deck game mode) not startable.
fn portal_missing(error: &str) -> bool {
    matches!(
        error,
        "org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner"
    ) || error.starts_with("org.freedesktop.DBus.Error.Spawn.")
}

/// `a{sv}` options of `OpenFile`/`SaveFile`.
/// `parent` is the window the dialog belongs to, or empty.
fn request_body(dialog: &Dialog, parent: &str, token: &str, folder: &Path, name: &str) -> Vec<u8> {
    let filters: Vec<(&str, &[&str])> = dialog.filters.iter().copied().chain([ALL_FILES]).collect();
    let mut body = Writer::default();
    body.string(parent);
    body.string(dialog.title);
    body.array(8, |options| {
        options.entry("handle_token", "s", |w| w.string(token));
        options.entry("modal", "b", |w| w.u32(1));
        options.entry("current_folder", "ay", |w| {
            w.array(1, |w| {
                w.bytes(folder.as_os_str().as_bytes());
                w.u8(0);
            });
        });
        if dialog.directory {
            options.entry("directory", "b", |w| w.u32(1));
        } else {
            options.entry("filters", "a(sa(us))", |w| {
                w.array(8, |w| {
                    for (title, patterns) in &filters {
                        w.filter(title, patterns);
                    }
                });
            });
            options.entry("current_filter", "(sa(us))", |w| {
                w.filter(filters[0].0, filters[0].1);
            });
        }
        if dialog.save {
            options.entry("current_name", "s", |w| w.string(name));
        }
    });
    body.buf
}

/// D-Bus marshalling, little-endian. Alignment is counted from the start of
/// what is being written; a body starts on an 8-byte boundary of its message,
/// so it can be written on its own.
#[derive(Default)]
struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn align(&mut self, to: usize) {
        while !self.buf.len().is_multiple_of(to) {
            self.buf.push(0);
        }
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    fn u8(&mut self, value: u8) {
        self.buf.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.align(4);
        self.bytes(&value.to_le_bytes());
    }

    /// Strings and object paths.
    fn string(&mut self, text: &str) {
        self.u32(text.len() as u32);
        self.bytes(text.as_bytes());
        self.u8(0);
    }

    fn signature(&mut self, text: &str) {
        self.u8(text.len() as u8);
        self.bytes(text.as_bytes());
        self.u8(0);
    }

    /// The length word, padding to the element alignment (present even when
    /// the array is empty), then the elements; the length is filled in after.
    fn array(&mut self, element_alignment: usize, elements: impl FnOnce(&mut Self)) {
        self.u32(0);
        let length_at = self.buf.len() - 4;
        self.align(element_alignment);
        let start = self.buf.len();
        elements(self);
        let length = (self.buf.len() - start) as u32;
        self.buf[length_at..length_at + 4].copy_from_slice(&length.to_le_bytes());
    }

    /// One header field: `(y code, v value)`.
    fn field(&mut self, code: u8, signature: &str, value: &str) {
        self.align(8);
        self.u8(code);
        self.signature(signature);
        self.string(value);
    }

    /// One `{sv}` entry.
    fn entry(&mut self, key: &str, signature: &str, value: impl FnOnce(&mut Self)) {
        self.align(8);
        self.string(key);
        self.signature(signature);
        value(self);
    }

    /// One `(sa(us))` file filter; the glob kind is 0.
    fn filter(&mut self, title: &str, patterns: &[&str]) {
        self.align(8);
        self.string(title);
        self.array(8, |w| {
            for pattern in patterns {
                w.align(8);
                w.u32(0);
                w.string(pattern);
            }
        });
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    depth: u8,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            depth: 0,
        }
    }

    fn align(&mut self, to: usize) -> io::Result<()> {
        let aligned = self.pos.checked_next_multiple_of(to).ok_or_else(bad)?;
        if aligned > self.data.len() {
            return Err(bad());
        }
        self.pos = aligned;
        Ok(())
    }

    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(count).ok_or_else(bad)?;
        let bytes = self.data.get(self.pos..end).ok_or_else(bad)?;
        self.pos = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> io::Result<u32> {
        self.align(4)?;
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn string(&mut self) -> io::Result<String> {
        let length = self.u32()? as usize;
        let bytes = self.take(length)?.to_vec();
        if self.u8()? != 0 {
            return Err(bad());
        }
        String::from_utf8(bytes).map_err(|_| bad())
    }

    fn signature(&mut self) -> io::Result<Vec<u8>> {
        let length = self.u8()? as usize;
        let bytes = self.take(length)?.to_vec();
        if self.u8()? != 0 {
            return Err(bad());
        }
        Ok(bytes)
    }

    /// Steps over one value of the first complete type in `signature` and
    /// returns the rest of the signature.
    fn skip<'s>(&mut self, signature: &'s [u8]) -> io::Result<&'s [u8]> {
        if self.depth >= 32 {
            return Err(bad());
        }
        self.depth += 1;
        let rest = self.skip_one(signature);
        self.depth -= 1;
        rest
    }

    fn skip_one<'s>(&mut self, signature: &'s [u8]) -> io::Result<&'s [u8]> {
        let (&code, rest) = signature.split_first().ok_or_else(bad)?;
        match code {
            b'y' => {
                self.take(1)?;
            }
            b'n' | b'q' | b'b' | b'i' | b'u' | b'h' | b'x' | b't' | b'd' => {
                let size = match code {
                    b'n' | b'q' => 2,
                    b'x' | b't' | b'd' => 8,
                    _ => 4,
                };
                self.align(size)?;
                self.take(size)?;
            }
            b's' | b'o' => {
                self.string()?;
            }
            b'g' => {
                self.signature()?;
            }
            b'v' => {
                let inner = self.signature()?;
                self.skip(&inner)?;
            }
            b'a' => {
                let length = type_length(rest).ok_or_else(bad)?;
                let (element, after) = rest.split_at(length);
                let count = self.u32()? as usize;
                self.align(alignment(element[0]))?;
                let end = self.pos.checked_add(count).ok_or_else(bad)?;
                if end > self.data.len() {
                    return Err(bad());
                }
                while self.pos < end {
                    // An empty struct takes no bytes; without this check the
                    // loop would never end.
                    let before = self.pos;
                    self.skip(element)?;
                    if self.pos == before {
                        return Err(bad());
                    }
                }
                if self.pos != end {
                    return Err(bad());
                }
                return Ok(after);
            }
            b'(' | b'{' => {
                self.align(8)?;
                let close = if code == b'(' { b')' } else { b'}' };
                let mut inner = rest;
                while *inner.first().ok_or_else(bad)? != close {
                    inner = self.skip(inner)?;
                }
                return Ok(&inner[1..]);
            }
            _ => return Err(bad()),
        }
        Ok(rest)
    }
}

/// Bytes of the first complete type in `signature`.
fn type_length(signature: &[u8]) -> Option<usize> {
    match *signature.first()? {
        b'a' => Some(1 + type_length(&signature[1..])?),
        open @ (b'(' | b'{') => {
            let close = if open == b'(' { b')' } else { b'}' };
            let mut at = 1;
            while *signature.get(at)? != close {
                at += type_length(&signature[at..])?;
            }
            Some(at + 1)
        }
        _ => Some(1),
    }
}

fn alignment(code: u8) -> usize {
    match code {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h' => 4,
        _ => 8,
    }
}

#[cfg(test)]
#[path = "../tests/unit/source_picker_linux.rs"]
mod tests;

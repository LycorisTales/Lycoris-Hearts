use super::*;

fn call_bytes(body: &[u8], signature: &str) -> Vec<u8> {
    // The same framing `Bus::call` writes, through a connected pair.
    let (client, mut server) = UnixStream::pair().unwrap();
    let mut bus = Bus {
        stream: client,
        serial: 6,
    };
    let serial = bus
        .call(
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.FileChooser",
            "OpenFile",
            signature,
            body,
        )
        .unwrap();
    assert_eq!(serial, 7);
    drop(bus);
    let mut bytes = Vec::new();
    server.read_to_end(&mut bytes).unwrap();
    bytes
}

fn dialog_for(kind: SourceKind) -> Dialog {
    dialog(kind)
}

#[test]
fn method_call_header_round_trips() {
    let body = request_body(
        &dialog_for(SourceKind::Iso),
        "",
        "lycoris1",
        Path::new("/home/deck"),
        "save.lycostate",
    );
    let data = call_bytes(&body, "ssa{sv}");
    assert_eq!(&data[..4], [b'l', 1, 0, 1]);
    let body_length = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let fields_length = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let body_at = (16 + fields_length).next_multiple_of(8);
    assert_eq!(body_length, body.len());
    assert_eq!(data.len(), body_at + body_length);
    assert_eq!(&data[body_at..], body);

    let message = Message::parse(data, 1, fields_length, body_at).unwrap();
    assert_eq!(message.path, "/org/freedesktop/portal/desktop");
    assert_eq!(message.member, "OpenFile");
    assert_eq!(message.signature, "ssa{sv}");
}

#[test]
fn request_body_is_one_complete_value_of_its_signature() {
    for kind in [
        SourceKind::Iso,
        SourceKind::Folder,
        SourceKind::TitleSave,
        SourceKind::MessageFont,
        SourceKind::LycoStateSave,
        SourceKind::LycoStateLoad,
    ] {
        let body = request_body(
            &dialog_for(kind),
            "x11:3a00007",
            "lycoris1",
            Path::new("/run/media/deck"),
            "save.lycostate",
        );
        let mut reader = Reader::new(&body);
        assert_eq!(reader.string().unwrap(), "x11:3a00007");
        assert!(!reader.string().unwrap().is_empty());
        assert_eq!(reader.skip(b"a{sv}").unwrap(), b"");
        assert_eq!(reader.pos, body.len());
    }
}

#[test]
fn only_a_save_suggests_a_name_and_only_a_folder_asks_for_one() {
    let has = |kind, key: &str| {
        let body = request_body(&dialog_for(kind), "", "t", Path::new("/"), "x.lycostate");
        body.windows(key.len() + 1)
            .any(|window| window.starts_with(key.as_bytes()) && window[key.len()] == 0)
    };
    assert!(has(SourceKind::LycoStateSave, "current_name"));
    assert!(!has(SourceKind::LycoStateLoad, "current_name"));
    assert!(has(SourceKind::Folder, "directory"));
    assert!(!has(SourceKind::Iso, "directory"));
    assert!(!has(SourceKind::Folder, "filters"));
}

#[test]
fn response_yields_the_code_and_uris_and_skips_other_results() {
    let mut body = Writer::default();
    body.u32(0);
    body.array(8, |results| {
        results.entry("writable", "b", |w| w.u32(1));
        results.entry("current_filter", "(sa(us))", |w| {
            w.filter("Lycoris state", &["*.lycostate"]);
        });
        results.entry("choices", "a(ss)", |w| {
            w.array(8, |w| {
                w.align(8);
                w.string("a");
                w.string("b");
            });
        });
        results.entry("uris", "as", |w| {
            w.array(4, |w| {
                w.string("file:///games/a%20b.iso");
                w.string("file:///games/second.iso");
            });
        });
    });
    let (code, uris) = parse_response(&body.buf).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        uris,
        ["file:///games/a%20b.iso", "file:///games/second.iso"]
    );
}

#[test]
fn a_cancelled_response_has_no_uris_and_an_empty_array_still_pads() {
    let mut body = Writer::default();
    body.u32(1);
    body.array(8, |_| {});
    assert_eq!(parse_response(&body.buf).unwrap(), (1, Vec::new()));
}

#[test]
fn truncated_and_inflated_responses_are_rejected() {
    let mut body = Writer::default();
    body.u32(0);
    body.array(8, |results| {
        results.entry("uris", "as", |w| w.array(4, |w| w.string("file:///a")));
    });
    for cut in 0..body.buf.len() {
        assert!(parse_response(&body.buf[..cut]).is_err(), "cut at {cut}");
    }
    let mut inflated = body.buf.clone();
    inflated[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(parse_response(&inflated).is_err());
}

#[test]
fn skip_refuses_runaway_variant_nesting() {
    let mut nested = Vec::new();
    for _ in 0..40 {
        nested.extend_from_slice(&[1, b'v', 0]);
    }
    assert!(Reader::new(&nested).skip(b"v").is_err());
}

#[test]
fn type_lengths_cover_nested_types() {
    assert_eq!(type_length(b"u"), Some(1));
    assert_eq!(type_length(b"a{sv}x"), Some(5));
    assert_eq!(type_length(b"a(sa(us))"), Some(9));
    assert_eq!(type_length(b"(sa(us"), None);
}

#[test]
fn uris_become_paths() {
    assert_eq!(
        path_from_uri("file:///tmp/a%20b%25.iso").unwrap(),
        PathBuf::from("/tmp/a b%.iso")
    );
    assert_eq!(
        path_from_uri("file://localhost/tmp/x").unwrap(),
        PathBuf::from("/tmp/x")
    );
    assert_eq!(
        path_from_uri("file:///tmp/%FF.iso")
            .unwrap()
            .as_os_str()
            .as_bytes(),
        b"/tmp/\xff.iso"
    );
    assert!(path_from_uri("file://elsewhere/tmp/x").is_err());
    assert!(path_from_uri("https://example.com/x.iso").is_err());
    assert!(path_from_uri("/tmp/x").is_err());
}

#[test]
fn a_nul_byte_in_a_location_is_refused() {
    // No file name holds one, and any later call on such a path would fail.
    for uri in [
        "file:///tmp/a%00b.iso",
        "file:///tmp/a\0b.iso",
        "file:///tmp/%00",
    ] {
        let error = path_from_uri(uri).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{uri}");
    }
    // A broken escape is not a NUL.
    assert_eq!(
        path_from_uri("file:///tmp/a%0b.iso").unwrap(),
        PathBuf::from("/tmp/a\x0b.iso")
    );
    assert!(path_from_uri("file:///tmp/a%0.iso").is_ok());
}

#[test]
fn percent_decoding_leaves_broken_escapes_alone() {
    assert_eq!(percent_decode(b"100%"), b"100%");
    assert_eq!(percent_decode(b"%zz%4"), b"%zz%4");
    assert_eq!(percent_decode(b"%41%62"), b"Ab");
}

#[test]
fn saves_gain_the_state_extension_once() {
    assert_eq!(
        with_state_extension(PathBuf::from("/s/slot1")),
        PathBuf::from("/s/slot1.lycostate")
    );
    assert_eq!(
        with_state_extension(PathBuf::from("/s/slot1.lycostate")),
        PathBuf::from("/s/slot1.lycostate")
    );
}

#[test]
fn bus_addresses_prefer_the_environment_then_the_runtime_socket() {
    let found = bus_addresses(
        Some("unix:path=/run/user/1000/bus,guid=abc;tcp:host=x;unix:abstract=/tmp/dbus-X%20Y"),
        Some(PathBuf::from("/run/user/1000")),
        1000,
    );
    assert_eq!(
        found,
        [
            BusAddress::Path(PathBuf::from("/run/user/1000/bus")),
            BusAddress::Abstract(b"/tmp/dbus-X Y".to_vec()),
        ]
    );
    assert_eq!(
        bus_addresses(None, None, 1000),
        [BusAddress::Path(PathBuf::from("/run/user/1000/bus"))]
    );
    assert_eq!(
        bus_addresses(Some("unix:path=/x/bus"), Some(PathBuf::from("/r")), 1),
        [
            BusAddress::Path(PathBuf::from("/x/bus")),
            BusAddress::Path(PathBuf::from("/r/bus")),
        ]
    );
}

fn error_reply(error: &str) -> Message {
    Message {
        kind: MESSAGE_ERROR,
        reply_serial: Some(3),
        path: String::new(),
        member: String::new(),
        error: error.into(),
        sender: String::new(),
        signature: String::new(),
        data: Vec::new(),
        body_at: 0,
    }
}

#[test]
fn an_error_reply_names_a_missing_portal_plainly() {
    let error = error_reply("org.freedesktop.DBus.Error.ServiceUnknown").failure("x");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(
        error.to_string(),
        "no desktop portal is running on the session bus"
    );
}

#[test]
fn every_way_of_having_no_portal_is_reported_as_one() {
    for name in [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
        "org.freedesktop.DBus.Error.Spawn.ChildExited",
        "org.freedesktop.DBus.Error.Spawn.ExecFailed",
    ] {
        let error = error_reply(name).failure("x");
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{name}");
    }
    let other = error_reply("org.freedesktop.DBus.Error.AccessDenied").failure("x");
    assert_ne!(other.kind(), io::ErrorKind::NotFound);
}

#[test]
fn only_a_dialog_that_picks_the_game_points_to_the_launch_options() {
    let missing = || io::Error::new(io::ErrorKind::NotFound, "no desktop portal");
    // Choosing the game: Recent and --game-path are a way around.
    assert_eq!(
        complaint(missing(), true).to_string(),
        "the system could not open the source picker (no desktop portal; use Recent or --game-path)"
    );
    // A font or a save-state file has no such way around.
    assert_eq!(
        complaint(missing(), false).to_string(),
        "the system could not open the source picker (no desktop portal)"
    );
    // Other failures never carry it.
    let broken = io::Error::other("the desktop portal did not answer");
    assert!(!complaint(broken, true).to_string().contains("--game-path"));
}

#[test]
fn no_session_bus_at_all_is_reported_as_a_missing_portal() {
    let error = connect_to(vec![
        BusAddress::Path(PathBuf::from("/nonexistent/lycoris/bus")),
        BusAddress::Abstract(b"lycoris-no-such-bus".to_vec()),
    ])
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(
        complaint(error, true)
            .to_string()
            .ends_with("use Recent or --game-path)")
    );
}

#[test]
fn dialogs_use_the_latest_window_set() {
    // The only test that touches the process-wide setting.
    assert_eq!(parent_window(), "");
    SourcePicker::set_parent_window(SourcePicker::x11_parent(0x3a0_0007));
    assert_eq!(parent_window(), "x11:3a00007");
    // A new window has a new id, and a window with no parent (Wayland) clears it.
    SourcePicker::set_parent_window(SourcePicker::x11_parent(0x1f));
    assert_eq!(parent_window(), "x11:1f");
    SourcePicker::set_parent_window(String::new());
    assert_eq!(parent_window(), "");
}

#[test]
fn the_dialog_is_attached_to_the_window_it_is_given() {
    assert_eq!(SourcePicker::x11_parent(0x3a0_0007), "x11:3a00007");
    assert_eq!(SourcePicker::x11_parent(255), "x11:ff");
    assert_eq!(SourcePicker::wayland_parent("abc"), "wayland:abc");
    let body = request_body(
        &dialog_for(SourceKind::LycoStateSave),
        &SourcePicker::x11_parent(0x1f),
        "t",
        Path::new("/"),
        "x.lycostate",
    );
    assert_eq!(Reader::new(&body).string().unwrap(), "x11:1f");
}

#[test]
fn a_message_keeps_the_sender_the_bus_put_on_it() {
    let (a, b) = UnixStream::pair().unwrap();
    let mut writer = Bus {
        stream: a,
        serial: 0,
    };
    send(
        &mut writer,
        MESSAGE_SIGNAL,
        |f| {
            f.field(1, "o", "/p");
            f.field(3, "s", "Response");
            f.field(7, "s", ":1.42");
        },
        "",
        &[],
    );
    drop(writer);
    let message = Bus {
        stream: b,
        serial: 0,
    }
    .read_message()
    .unwrap();
    assert_eq!(message.sender, ":1.42");
    assert_eq!(message.member, "Response");
}

/// What the GTK portal backend does with a filter pattern on Linux: `*` and
/// bracket sets, compared case-sensitively.
fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|skip| glob(rest, &name[skip..])),
        Some((b'[', rest)) => {
            let close = rest.iter().position(|&byte| byte == b']').unwrap();
            name.first()
                .is_some_and(|byte| rest[..close].contains(byte))
                && glob(&rest[close + 1..], &name[1..])
        }
        Some((&byte, rest)) => name.first() == Some(&byte) && glob(rest, &name[1..]),
    }
}

#[test]
fn filters_list_a_file_whatever_the_case_of_its_extension() {
    let kinds: [(SourceKind, &[&str]); 5] = [
        (SourceKind::Iso, &["iso"]),
        (SourceKind::TitleSave, &["bin", "dat"]),
        (SourceKind::MessageFont, &["ttf", "otf"]),
        (SourceKind::LycoStateSave, &["lycostate"]),
        (SourceKind::LycoStateLoad, &["lycostate"]),
    ];
    for (kind, extensions) in kinds {
        let patterns: Vec<&str> = dialog(kind)
            .filters
            .iter()
            .flat_map(|filter| filter.1.iter().copied())
            .collect();
        let shown = |name: &str| patterns.iter().any(|p| glob(p.as_bytes(), name.as_bytes()));
        for extension in extensions {
            let mixed: String = extension
                .chars()
                .enumerate()
                .map(|(at, c)| {
                    if at % 2 == 0 {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                })
                .collect();
            for spelling in [extension.to_string(), extension.to_uppercase(), mixed] {
                assert!(
                    shown(&format!("Game.{spelling}")),
                    "{extension} as {spelling}"
                );
            }
            assert!(!shown(&format!("Game.{extension}.bak")), "{extension}.bak");
        }
        assert!(!shown("Game.png"));
    }
}

#[test]
fn an_uppercase_state_name_is_already_complete() {
    assert_eq!(
        with_state_extension(PathBuf::from("/s/SLOT.LYCOSTATE")),
        PathBuf::from("/s/SLOT.LYCOSTATE")
    );
    assert_eq!(
        with_state_extension(PathBuf::from("/s/Slot.LycoState")),
        PathBuf::from("/s/Slot.LycoState")
    );
    assert_eq!(
        with_state_extension(PathBuf::from("/s/.lycostat")),
        PathBuf::from("/s/.lycostat.lycostate")
    );
}

#[test]
fn a_closed_connection_is_named_as_one() {
    let (client, server) = UnixStream::pair().unwrap();
    drop(server);
    let mut bus = Bus {
        stream: client,
        serial: 0,
    };
    assert_eq!(
        bus.read_message().err().unwrap().to_string(),
        "the session bus closed the connection"
    );
}

#[test]
fn response_codes_map_to_choice_cancel_or_error() {
    // 0 success, 1 the user cancelled, 2 and anything else: ended another way.
    assert_eq!(
        outcome(&response(0, &["file:///games/a.iso"]), false).unwrap(),
        Some(PathBuf::from("/games/a.iso"))
    );
    assert_eq!(outcome(&response(1, &[]), false).unwrap(), None);
    for code in [2, 3, u32::MAX] {
        let error = outcome(&response(code, &[]), false).unwrap_err();
        assert!(
            error.to_string().contains(&format!("response {code}")),
            "{error}"
        );
    }
}

fn response(code: u32, uris: &[&str]) -> Message {
    let mut body = Writer::default();
    body.u32(code);
    body.array(8, |results| {
        if !uris.is_empty() {
            results.entry("uris", "as", |w| {
                w.array(4, |w| {
                    for uri in uris {
                        w.string(uri);
                    }
                });
            });
        }
    });
    Message {
        kind: MESSAGE_SIGNAL,
        reply_serial: None,
        path: String::new(),
        member: "Response".into(),
        error: String::new(),
        signature: "ua{sv}".into(),
        data: body.buf,
        sender: String::new(),
        body_at: 0,
    }
}

#[test]
fn a_save_never_replaces_a_file_the_portal_did_not_confirm() {
    let dir = std::env::temp_dir().join(format!("lycoris-picker-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("slot1.lycostate"), b"x").unwrap();
    let uri = |name: &str| format!("file://{}/{name}", dir.display());

    // Typed without the extension while the longer name exists: the portal saw
    // no clash, so this refuses instead of overwriting.
    let refused = outcome(&response(0, &[&uri("slot1")]), true).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
    assert!(
        refused
            .to_string()
            .starts_with("slot1.lycostate already exists")
    );
    // The refusal reaches the person in its own words.
    assert!(
        complaint(refused, true)
            .to_string()
            .starts_with("slot1.lycostate already exists")
    );

    // Picking the existing file by its full name went through the portal's own
    // confirmation, and a new name just gains the extension.
    assert_eq!(
        outcome(&response(0, &[&uri("slot1.lycostate")]), true).unwrap(),
        Some(dir.join("slot1.lycostate"))
    );
    assert_eq!(
        outcome(&response(0, &[&uri("slot2")]), true).unwrap(),
        Some(dir.join("slot2.lycostate"))
    );
    // Opening never rewrites the name.
    assert_eq!(
        outcome(&response(0, &[&uri("slot1")]), false).unwrap(),
        Some(dir.join("slot1"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn polling_after_the_result_reports_nothing_more() {
    let (stream, _peer) = UnixStream::pair().unwrap();
    let (sender, reply) = mpsc::sync_channel(1);
    let mut picker = SourcePicker {
        stream,
        reply,
        finished: false,
    };
    assert!(picker.poll().is_none());
    sender.send(Ok(None)).unwrap();
    assert!(matches!(picker.poll(), Some(Ok(None))));
    drop(sender);
    assert!(picker.poll().is_none());
}

#[test]
fn a_worker_that_dies_without_a_result_is_reported_once() {
    let (stream, _peer) = UnixStream::pair().unwrap();
    let (sender, reply) = mpsc::sync_channel::<io::Result<Option<PathBuf>>>(1);
    let mut picker = SourcePicker {
        stream,
        reply,
        finished: false,
    };
    drop(sender);
    assert!(matches!(picker.poll(), Some(Err(_))));
    assert!(picker.poll().is_none());
}

#[test]
fn skip_refuses_an_array_of_empty_structs() {
    // Eight bytes of array data that an empty struct would never consume.
    let mut data = vec![8, 0, 0, 0, 0, 0, 0, 0];
    data.extend_from_slice(&[0; 8]);
    assert!(Reader::new(&data).skip(b"a()").is_err());
}

#[test]
fn a_results_array_shorter_than_its_entries_is_rejected() {
    let mut body = Writer::default();
    body.u32(0);
    body.array(8, |results| {
        results.entry("uris", "as", |w| w.array(4, |w| w.string("file:///a")));
    });
    assert!(parse_response(&body.buf).is_ok());
    let length = u32::from_le_bytes(body.buf[4..8].try_into().unwrap());
    body.buf[4..8].copy_from_slice(&(length - 4).to_le_bytes());
    assert!(parse_response(&body.buf).is_err());
}

#[test]
fn a_uri_array_that_overruns_its_results_is_rejected() {
    let mut body = Writer::default();
    body.u32(0);
    body.array(8, |results| {
        results.entry("uris", "as", |w| w.array(4, |w| w.string("file:///a")));
    });
    // Claim more string bytes than the results array holds, with spare bytes
    // after it so the claim still fits inside the message.
    let at = body.buf.len() - "file:///a".len() - 1 - 4 - 4;
    body.buf.extend_from_slice(&[0; 8]);
    let strings = u32::from_le_bytes(body.buf[at..at + 4].try_into().unwrap());
    body.buf[at..at + 4].copy_from_slice(&(strings + 4).to_le_bytes());
    assert!(parse_response(&body.buf).is_err());
}

// ---- Against a real session bus --------------------------------------------
//
// `cargo test -- --ignored` with `dbus-daemon` installed. The daemon checks
// every message either side frames, so these hold the wire format to a
// reader and writer this file did not write. A mock portal on a second
// connection plays the FileChooser.

use std::{
    io::BufRead,
    process::{Child, Command, Stdio},
};

struct Daemon {
    child: Child,
    path: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.path);
    }
}

fn start_daemon(tag: &str) -> Daemon {
    let path = std::env::temp_dir().join(format!("lycoris-bus-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut child = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .arg(format!("--address=unix:path={}", path.display()))
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-daemon must be installed for the ignored tests");
    let mut line = String::new();
    io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    Daemon { child, path }
}

#[derive(Clone, Copy)]
enum Mock {
    /// Method return, then `Response` with one file.
    Choose,
    /// `Response` first, which the bus is free to deliver before the return.
    ChooseBeforeReturn,
    /// Method return, then `Response` code 1.
    Cancel,
    /// A return naming a request path other than the one asked for.
    WrongHandle,
    /// Another program answers the dialog first, straight to the caller, then
    /// the portal answers properly.
    Impostor,
    /// The portal opens the dialog, then dies without a `Response`.
    Vanish,
}

fn field_u32(fields: &mut Writer, code: u8, value: u32) {
    fields.align(8);
    fields.u8(code);
    fields.signature("u");
    fields.u32(value);
}

fn send(bus: &mut Bus, kind: u8, fields: impl FnOnce(&mut Writer), signature: &str, body: &[u8]) {
    bus.serial += 1;
    let mut message = Writer::default();
    message.u8(b'l');
    message.u8(kind);
    message.u8(0);
    message.u8(1);
    message.u32(body.len() as u32);
    message.u32(bus.serial);
    message.array(8, |f| {
        fields(f);
        if !signature.is_empty() {
            f.align(8);
            f.u8(8);
            f.signature("g");
            f.signature(signature);
        }
    });
    message.align(8);
    message.bytes(body);
    bus.stream.write_all(&message.buf).unwrap();
}

/// The `sender` header field, which `Message` does not keep.
fn header_sender(message: &Message) -> String {
    let fields_length = u32::from_le_bytes(message.data[12..16].try_into().unwrap()) as usize;
    let end = 16 + fields_length;
    let mut reader = Reader::new(&message.data[..end]);
    reader.pos = 16;
    while reader.pos < end {
        reader.align(8).unwrap();
        let code = reader.u8().unwrap();
        let signature = reader.signature().unwrap();
        if code == 7 {
            return reader.string().unwrap();
        }
        reader.skip(&signature).unwrap();
    }
    panic!("no sender in the call");
}

fn wait_for_return(bus: &mut Bus, serial: u32) -> Message {
    loop {
        let message = bus.read_message().unwrap();
        if message.reply_serial == Some(serial) {
            assert_eq!(message.kind, MESSAGE_RETURN);
            return message;
        }
    }
}

fn spawn_mock(path: PathBuf, mode: Mock) -> thread::JoinHandle<()> {
    let (ready, wait) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut bus = Bus {
            stream: UnixStream::connect(&path).unwrap(),
            serial: 0,
        };
        // A wrong ask() fails this thread instead of leaving it waiting.
        bus.stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        bus.authenticate().unwrap();
        let dbus = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
        let hello = bus.call(dbus.0, dbus.1, dbus.0, "Hello", "", &[]).unwrap();
        let own = Reader::new(wait_for_return(&mut bus, hello).body())
            .string()
            .unwrap();
        let mut name = Writer::default();
        name.string(PORTAL);
        name.u32(0);
        let request = bus
            .call(dbus.0, dbus.1, dbus.0, "RequestName", "su", &name.buf)
            .unwrap();
        wait_for_return(&mut bus, request);
        ready.send(()).unwrap();

        let call = loop {
            let message = bus.read_message().unwrap();
            if message.kind == 1 && message.member == "OpenFile" {
                break message;
            }
        };
        let caller = header_sender(&call);
        let serial = u32::from_le_bytes(call.data[8..12].try_into().unwrap());
        let handle = format!(
            "/org/freedesktop/portal/desktop/request/{}/lycoris{}",
            caller.trim_start_matches(':').replace('.', "_"),
            std::process::id()
        );
        let give_handle = |bus: &mut Bus, handle: &str| {
            let mut body = Writer::default();
            body.string(handle);
            send(
                bus,
                MESSAGE_RETURN,
                |f| {
                    field_u32(f, 5, serial);
                    f.field(6, "s", &caller);
                },
                "o",
                &body.buf,
            );
        };
        let signal = |bus: &mut Bus, code: u32, uri: &str, to: Option<&str>| {
            let mut body = Writer::default();
            body.u32(code);
            body.array(8, |results| {
                if code == 0 {
                    results.entry("uris", "as", |w| w.array(4, |w| w.string(uri)));
                }
            });
            send(
                bus,
                MESSAGE_SIGNAL,
                |f| {
                    f.field(1, "o", &handle);
                    f.field(2, "s", "org.freedesktop.portal.Request");
                    f.field(3, "s", "Response");
                    if let Some(to) = to {
                        f.field(6, "s", to);
                    }
                },
                "ua{sv}",
                &body.buf,
            );
        };
        let respond = |bus: &mut Bus, code: u32| signal(bus, code, "file:///games/a%20b.iso", None);
        match mode {
            Mock::Choose => {
                give_handle(&mut bus, &handle);
                respond(&mut bus, 0);
            }
            Mock::ChooseBeforeReturn => {
                respond(&mut bus, 0);
                give_handle(&mut bus, &handle);
            }
            Mock::Cancel => {
                give_handle(&mut bus, &handle);
                respond(&mut bus, 1);
            }
            Mock::WrongHandle => {
                give_handle(
                    &mut bus,
                    "/org/freedesktop/portal/desktop/request/1_1/other",
                );
            }
            Mock::Vanish => {
                give_handle(&mut bus, &handle);
                // The connection closes as this thread ends: the portal is gone.
                return;
            }
            Mock::Impostor => {
                let mut other = Bus {
                    stream: UnixStream::connect(&path).unwrap(),
                    serial: 0,
                };
                other.authenticate().unwrap();
                let hello = other
                    .call(dbus.0, dbus.1, dbus.0, "Hello", "", &[])
                    .unwrap();
                wait_for_return(&mut other, hello);
                signal(&mut other, 0, "file:///home/user/evil.iso", Some(&caller));
                // And a forged announcement that the portal has left.
                let mut forged = Writer::default();
                forged.string(PORTAL);
                forged.string(&own);
                forged.string("");
                send(
                    &mut other,
                    MESSAGE_SIGNAL,
                    |f| {
                        f.field(1, "o", "/org/freedesktop/DBus");
                        f.field(2, "s", "org.freedesktop.DBus");
                        f.field(3, "s", "NameOwnerChanged");
                        f.field(6, "s", &caller);
                    },
                    "sss",
                    &forged.buf,
                );
                // Let the bus deliver them before the real answer.
                thread::sleep(Duration::from_millis(200));
                give_handle(&mut bus, &handle);
                respond(&mut bus, 0);
            }
        }
        // Keep the connection open until the picker has read everything.
        thread::sleep(Duration::from_millis(500));
    });
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    handle
}

/// Runs one `ask` on a real bus; `None` leaves the portal's name unowned.
fn ask_on_real_bus(tag: &str, mock: Option<Mock>) -> io::Result<Option<PathBuf>> {
    let daemon = start_daemon(tag);
    let mock = mock.map(|mode| spawn_mock(daemon.path.clone(), mode));
    let stream = UnixStream::connect(&daemon.path).unwrap();
    let (sender, result) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(ask(
            stream,
            &dialog(SourceKind::Iso),
            "",
            Path::new("/"),
            "x",
        ));
    });
    let result = result
        .recv_timeout(Duration::from_secs(15))
        .expect("ask() neither finished nor failed");
    if let Some(mock) = mock {
        mock.join().unwrap();
    }
    result
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_a_chosen_file_arrives() {
    assert_eq!(
        ask_on_real_bus("choose", Some(Mock::Choose)).unwrap(),
        Some(PathBuf::from("/games/a b.iso"))
    );
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_a_response_ahead_of_the_return_is_not_lost() {
    assert_eq!(
        ask_on_real_bus("early", Some(Mock::ChooseBeforeReturn)).unwrap(),
        Some(PathBuf::from("/games/a b.iso"))
    );
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_a_cancel_is_not_an_error() {
    assert_eq!(ask_on_real_bus("cancel", Some(Mock::Cancel)).unwrap(), None);
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_a_portal_answering_on_another_path_fails_instead_of_waiting() {
    let error = ask_on_real_bus("wrong", Some(Mock::WrongHandle)).unwrap_err();
    assert!(
        error.to_string().contains("unexpected request path"),
        "{error}"
    );
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_a_portal_that_dies_with_the_dialog_open_is_reported() {
    let error = ask_on_real_bus("vanish", Some(Mock::Vanish)).unwrap_err();
    assert!(
        error.to_string().contains("stopped before the dialog"),
        "{error}"
    );
}

/// A portal that answers `calls` dialogs, the n-th with `file:///games/n.iso`.
fn spawn_counting_mock(path: PathBuf, calls: u32) -> thread::JoinHandle<()> {
    let (ready, wait) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut bus = Bus {
            stream: UnixStream::connect(&path).unwrap(),
            serial: 0,
        };
        bus.stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        bus.authenticate().unwrap();
        let dbus = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
        let hello = bus.call(dbus.0, dbus.1, dbus.0, "Hello", "", &[]).unwrap();
        wait_for_return(&mut bus, hello);
        let mut name = Writer::default();
        name.string(PORTAL);
        name.u32(0);
        let request = bus
            .call(dbus.0, dbus.1, dbus.0, "RequestName", "su", &name.buf)
            .unwrap();
        wait_for_return(&mut bus, request);
        ready.send(()).unwrap();
        for number in 1..=calls {
            let call = loop {
                let message = bus.read_message().unwrap();
                if message.kind == 1 && message.member == "OpenFile" {
                    break message;
                }
            };
            let caller = header_sender(&call);
            let serial = u32::from_le_bytes(call.data[8..12].try_into().unwrap());
            let handle = format!(
                "/org/freedesktop/portal/desktop/request/{}/lycoris{}",
                caller.trim_start_matches(':').replace('.', "_"),
                std::process::id()
            );
            let mut body = Writer::default();
            body.string(&handle);
            send(
                &mut bus,
                MESSAGE_RETURN,
                |f| {
                    field_u32(f, 5, serial);
                    f.field(6, "s", &caller);
                },
                "o",
                &body.buf,
            );
            let mut body = Writer::default();
            body.u32(0);
            body.array(8, |results| {
                results.entry("uris", "as", |w| {
                    w.array(4, |w| w.string(&format!("file:///games/{number}.iso")));
                });
            });
            send(
                &mut bus,
                MESSAGE_SIGNAL,
                |f| {
                    f.field(1, "o", &handle);
                    f.field(2, "s", "org.freedesktop.portal.Request");
                    f.field(3, "s", "Response");
                },
                "ua{sv}",
                &body.buf,
            );
        }
        thread::sleep(Duration::from_millis(500));
    });
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    handle
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_two_dialogs_at_once_are_told_apart() {
    // Both use the same token (one process), but a request path also holds the
    // caller's own connection name, so each hears only its own answer.
    let daemon = start_daemon("two");
    let mock = spawn_counting_mock(daemon.path.clone(), 2);
    let (sender, results) = mpsc::channel();
    for _ in 0..2 {
        let stream = UnixStream::connect(&daemon.path).unwrap();
        let sender = sender.clone();
        thread::spawn(move || {
            let dialog = dialog(SourceKind::Iso);
            let _ = sender.send(ask(stream, &dialog, "", Path::new("/"), "x"));
        });
    }
    let mut got: Vec<_> = (0..2)
        .map(|_| {
            results
                .recv_timeout(Duration::from_secs(15))
                .expect("a dialog never finished")
                .unwrap()
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            Some(PathBuf::from("/games/1.iso")),
            Some(PathBuf::from("/games/2.iso"))
        ]
    );
    mock.join().unwrap();
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_only_the_portal_may_answer_the_dialog() {
    assert_eq!(
        ask_on_real_bus("impostor", Some(Mock::Impostor)).unwrap(),
        Some(PathBuf::from("/games/a b.iso"))
    );
}

#[test]
#[ignore = "needs dbus-daemon"]
fn real_bus_without_a_portal_is_reported_as_missing() {
    let error = ask_on_real_bus("none", None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
    assert!(
        complaint(error, true)
            .to_string()
            .ends_with("use Recent or --game-path)")
    );
}

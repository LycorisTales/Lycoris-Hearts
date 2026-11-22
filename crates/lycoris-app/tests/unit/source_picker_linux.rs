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
            "lycoris1",
            Path::new("/run/media/deck"),
            "save.lycostate",
        );
        let mut reader = Reader::new(&body);
        assert_eq!(reader.string().unwrap(), "");
        assert!(!reader.string().unwrap().is_empty());
        assert_eq!(reader.skip(b"a{sv}").unwrap(), b"");
        assert_eq!(reader.pos, body.len());
    }
}

#[test]
fn only_a_save_suggests_a_name_and_only_a_folder_asks_for_one() {
    let has = |kind, key: &str| {
        let body = request_body(&dialog_for(kind), "t", Path::new("/"), "x.lycostate");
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

#[test]
fn an_error_reply_names_a_missing_portal_plainly() {
    let message = Message {
        kind: MESSAGE_ERROR,
        reply_serial: Some(3),
        path: String::new(),
        member: String::new(),
        error: "org.freedesktop.DBus.Error.ServiceUnknown".into(),
        signature: "s".into(),
        data: Vec::new(),
        body_at: 0,
    };
    assert_eq!(
        message.failure("x").to_string(),
        "no desktop portal is running on the session bus"
    );
}

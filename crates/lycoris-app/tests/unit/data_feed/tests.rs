use super::*;

fn state() -> FeedState {
    FeedState {
        flags: vec![0; 256],
        values: vec![0; 256],
        party: [1, 0, 0, 0, 0],
        current_character: 1,
        map: Some(412),
        clock: 100,
        records: vec![[0; RECORD_BYTES]; PERSONAL_COUNT],
        person_maps: vec![0; PERSONAL_COUNT],
        routines: vec![0; PERSONAL_COUNT],
        inventory: vec![[908, 1, 0]],
        actors: vec![[1, 120, -40, 0]],
        landscape: vec![[0, 0, 0]],
        battle: Vec::new(),
        camera: Some([1000, 0, 0, 1000]),
    }
}

#[test]
fn changes_list_only_what_moved() {
    let before = state();
    assert_eq!(before.changes_since(&before), None);
    let mut after = before.clone();
    after.flags[31] = 1 << 21;
    after.records[46][0x10] = 0x10;
    after.person_maps[33] = 658;
    after.clock = 101;
    after.camera = Some([0, -1000, 1000, 0]);
    let changes = after.changes_since(&before).unwrap();
    let object = changes.as_object().unwrap();
    assert_eq!(object["flags"], json!({ "31": 1 << 21 }));
    assert_eq!(object["person_maps"], json!({ "33": 658 }));
    assert_eq!(object["clock"], json!(101));
    assert_eq!(object["camera"], json!([0, -1000, 1000, 0]));
    assert!(object["records"]["46"].as_str().unwrap()[0x20..0x22] == *"10");
    assert!(!object.contains_key("values") && !object.contains_key("inventory"));
}

#[test]
fn requests_must_name_this_machine() {
    let request = parse_request("GET /feed?x=1 HTTP/1.1\r\nHost: 127.0.0.1:47100\r\n\r\n").unwrap();
    assert_eq!(request.path, "/feed");
    assert!(host_allowed(request.host.as_deref(), 47100, false));
    assert!(host_allowed(Some("localhost:47100"), 47100, false));
    assert!(!host_allowed(Some("127.0.0.1:47101"), 47100, false));
    assert!(!host_allowed(Some("evil.example:47100"), 47100, false));
    assert!(!host_allowed(None, 47100, false));
    assert!(!host_allowed(Some("192.168.1.20:47100"), 47100, false));
    assert!(host_allowed(Some("192.168.1.20:47100"), 47100, true));
    assert!(!host_allowed(Some("192.168.1.20:47101"), 47100, true));
    assert!(!host_allowed(Some("evil.example:47100"), 47100, true));
}

#[test]
fn other_sites_are_refused() {
    let request = |headers: &str| {
        parse_request(&format!(
            "GET /feed HTTP/1.1\r\nHost: 127.0.0.1:47100\r\n{headers}\r\n"
        ))
        .unwrap()
    };
    assert!(site_allowed(&request("")));
    assert!(site_allowed(&request("Sec-Fetch-Site: same-origin\r\n")));
    assert!(site_allowed(&request("Sec-Fetch-Site: none\r\n")));
    assert!(site_allowed(&request("Origin: http://127.0.0.1:47100\r\n")));
    assert!(!site_allowed(&request("Sec-Fetch-Site: cross-site\r\n")));
    assert!(!site_allowed(&request("Sec-Fetch-Site: same-site\r\n")));
    assert!(!site_allowed(&request("Origin: https://evil.example\r\n")));
    assert!(!site_allowed(&request("Origin: http://localhost:3000\r\n")));
    assert!(!site_allowed(&request("Origin: null\r\n")));
}

#[test]
fn only_local_devices_reach_the_network_feed() {
    let allowed = |address: &str| peer_allowed(address.parse().unwrap());
    for address in [
        "127.0.0.1",
        "192.168.1.20",
        "10.0.0.5",
        "172.16.0.1",
        "172.31.255.1",
        "169.254.3.4",
    ] {
        assert!(allowed(address), "{address}");
    }
    for address in [
        "8.8.8.8",
        "172.32.0.1",
        "100.64.0.1",
        "203.0.113.9",
        "2001:db8::1",
    ] {
        assert!(!allowed(address), "{address}");
    }
}

#[test]
fn only_plain_page_names_are_served() {
    assert_eq!(page_relative("/"), Some(PathBuf::from("index.html")));
    assert_eq!(
        page_relative("/data/recruits.json"),
        Some(PathBuf::from("data").join("recruits.json"))
    );
    for refused in [
        "/../secret.html",
        "/data/../x.js",
        "/.hidden.css",
        "/a.exe",
        "/a/b/c/d.js",
        "/a\\b.js",
        "/a.b.js",
        "relative.js",
    ] {
        assert_eq!(page_relative(refused), None, "{refused}");
    }
}

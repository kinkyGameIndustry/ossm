//! The OSSM service against what the M5 remote (`OSSM-M5-Remote`) reads and
//! writes: the UUIDs it looks for, the WiFi settings payloads it writes and
//! the pattern list it parses.
//!
//! The vectors come from the remote's host test (`test/run.sh` there). With
//! `M5_REMOTE_VECTOR_DIR=<its output dir>` these tests also check the live
//! files, and with `OSSM_PATTERN_JSON_OUT=<file>` they write the pattern list
//! for the remote's test to parse.

use std::collections::BTreeMap;

use ble_remote::provisioning::{self, WifiMode};
use ble_remote::{
    ACCESS_KEY_UUID, CONTROL_CODE_UUID, MAX_PATTERN_LENGTH, PATTERN_LIST_UUID, SERVICE_UUID,
    WIFI_CONFIG_UUID, WIFI_STATUS_UUID, get_all_patterns_json,
};
use pattern_engine::pattern_list;

const UUIDS: &str = include_str!("vectors/remote_ble_uuids.txt");
const PAYLOADS: &str = include_str!("vectors/remote_wifi_payloads.txt");

/// `name value` lines, `#` comments; checked against the live file if given
fn vectors(golden: &str, file: &str) -> BTreeMap<String, String> {
    let parse = |text: &str| -> BTreeMap<String, String> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| {
                let (name, value) = line.split_once(' ').expect("name value");
                (name.to_string(), value.trim().to_string())
            })
            .collect()
    };
    let golden = parse(golden);
    if let Ok(dir) = std::env::var("M5_REMOTE_VECTOR_DIR") {
        let live = parse(&std::fs::read_to_string(format!("{dir}/{file}")).expect(file));
        assert_eq!(live, golden, "the remote changed: update tests/vectors/{file}");
    }
    golden
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// "522b443a-4f53-534d-0001-420badbabe69" as BLE sends it (little endian)
fn uuid_bytes(text: &str) -> Vec<u8> {
    let mut bytes = unhex(&text.replace('-', ""));
    bytes.reverse();
    bytes
}

#[test]
fn the_remote_finds_every_characteristic() {
    let uuids = vectors(UUIDS, "remote_ble_uuids.txt");
    let expected = [
        ("service", SERVICE_UUID),
        ("pattern_list", PATTERN_LIST_UUID),
        ("wifi_config", WIFI_CONFIG_UUID),
        ("wifi_status", WIFI_STATUS_UUID),
        ("control_code", CONTROL_CODE_UUID),
        ("access_key", ACCESS_KEY_UUID),
    ];
    assert_eq!(uuids.len(), expected.len());
    for (name, uuid) in expected {
        assert_eq!(uuid_bytes(&uuids[name]), uuid.as_raw(), "{name}");
    }
}

fn home(ssid: &str, password: &str) -> WifiMode {
    WifiMode::Home {
        ssid: ssid.try_into().unwrap(),
        password: password.try_into().unwrap(),
    }
}

#[test]
fn accepts_the_remotes_wifi_settings() {
    let payloads = vectors(PAYLOADS, "remote_wifi_payloads.txt");
    let longest_ssid = "S".repeat(32);
    let longest_password = "p".repeat(64);
    let expected = [
        ("direct", WifiMode::Direct),
        ("home", home("MyNetwork", "secret123")),
        ("home_open", home("Open Cafe", "")),
        ("home_longest", home(&longest_ssid, &longest_password)),
        ("home_utf8", home("Café ☕", "pässwörd")),
    ];
    assert_eq!(payloads.len(), expected.len());
    for (name, mode) in expected {
        let bytes = unhex(&payloads[name]);
        assert!(bytes.len() <= provisioning::MAX_PAYLOAD_LENGTH, "{name}");
        assert_eq!(provisioning::parse(&bytes), Some(mode.clone()), "{name}");
        // And the firmware's own encoding is the same bytes
        let mut encoded = heapless::Vec::new();
        provisioning::encode(&mode, &mut encoded);
        assert_eq!(encoded.as_slice(), bytes.as_slice(), "{name}");
    }
}

#[test]
fn rejects_broken_wifi_settings() {
    for bad in [
        &[][..],
        &[2, 0],             // another version
        &[1, 0, 0],          // direct with extra bytes
        &[1, 1, 0, 0],       // no SSID
        &[1, 1, 3, b'a'],    // SSID cut short
        &[1, 1, 1, b'a', 1], // password cut short
        &[1, 2],             // unknown mode
        &[1, 1, 1, 0xff, 0], // not UTF-8
    ] {
        assert_eq!(provisioning::parse(bad), None, "{bad:?}");
    }
    let mut too_long = vec![1, 1, 33];
    too_long.extend([b'a'; 33]);
    too_long.push(0);
    assert_eq!(provisioning::parse(&too_long), None);
}

#[test]
fn pattern_list_for_the_remote() {
    let json = get_all_patterns_json();
    let names: Vec<_> = pattern_list().iter().map(|meta| meta.name).collect();
    let expected: String = names
        .iter()
        .enumerate()
        .map(|(i, name)| format!(r#"{{"name":"{name}","idx":{i}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(json.as_str(), format!("[{expected}]"), "every pattern, none truncated");
    assert!(json.len() < MAX_PATTERN_LENGTH);
    // BLE attribute values are at most 512 bytes (Core spec Vol 3 Part F
    // 3.2.9): the remote's long read gets no more
    assert!(json.len() <= 512, "pattern list is {} bytes", json.len());
    // The remote cuts names at '"' and splits its roller at '\n'
    assert!(names.iter().all(|name| !name.contains('"') && !name.contains('\n')));
    println!("pattern list JSON: {} bytes", json.len());
    if let Ok(path) = std::env::var("OSSM_PATTERN_JSON_OUT") {
        std::fs::write(path, json.as_str()).unwrap();
    }
}

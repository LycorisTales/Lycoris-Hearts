use super::*;

/// The first occurrence prints in full; later ones print only when the count
/// reaches a power of two, and say the count.
#[test]
fn a_fault_prints_first_and_then_at_power_of_two_counts() {
    let mut log = FaultLog::default();
    let mut printed = Vec::new();
    for occurrence in 1..=17u64 {
        let message = format!("picture.test: tick {}: left out", 100 + occurrence);
        if let Some(line) = log.record("picture.test", &message) {
            printed.push((occurrence, line));
        }
    }
    let occurrences: Vec<u64> = printed.iter().map(|(count, _)| *count).collect();
    assert_eq!(occurrences, [1, 2, 4, 8, 16]);
    let lines: Vec<&str> = printed.iter().map(|(_, line)| line.as_str()).collect();
    assert_eq!(lines[0], "presenter: picture.test: tick 101: left out");
    assert_eq!(
        lines[1],
        "presenter: picture.test: tick 102: left out [picture.test x2]"
    );
    assert_eq!(
        lines[4],
        "presenter: picture.test: tick 116: left out [picture.test x16]"
    );
}

/// A second cause under one code is a fault of its own: it is not hidden
/// behind the first cause's count.
#[test]
fn another_cause_under_one_code_prints_its_own_first_line() {
    let mut log = FaultLog::default();
    let code = "presentation.failed";
    let scene = |tick: u64| format!("presentation.failed: tick {tick}: no scene");
    assert!(log.record(code, &scene(1)).is_some());
    assert!(log.record(code, &scene(2)).is_some());
    assert!(log.record(code, &scene(3)).is_none());
    let camera = "presentation.failed: tick 4: no camera";
    let first = log.record(code, camera);
    assert_eq!(first, Some(format!("presenter: {camera}")));
    // The same text under another code is counted apart too.
    let other = log.record("picture.other", &scene(5));
    assert_eq!(other, Some(format!("presenter: {}", scene(5))));
}

/// The table cannot grow without bound: faults met after it fills share one
/// count, which still prints first and at powers of two.
#[test]
fn faults_past_the_table_limit_share_one_count() {
    let mut log = FaultLog::default();
    let cause = |index: usize| -> String {
        let letter = |value: usize| char::from(b'a' + (value % 26) as u8);
        format!("picture.test: {}{}", letter(index), letter(index / 26))
    };
    for index in 0..MAX_FAULTS {
        assert!(log.record("picture.test", &cause(index)).is_some());
    }
    assert_eq!(log.counts.len(), MAX_FAULTS);
    let overflow: Vec<bool> = (MAX_FAULTS..MAX_FAULTS + 5)
        .map(|index| log.record("picture.test", &cause(index)).is_some())
        .collect();
    assert_eq!(overflow, [true, true, false, true, false]);
    assert_eq!(log.counts.len(), MAX_FAULTS + 1);
    // A fault already in the table keeps its own count.
    assert!(log.record("picture.test", &cause(0)).is_some());
}

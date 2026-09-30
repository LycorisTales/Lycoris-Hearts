use super::*;
use std::time::{Duration, UNIX_EPOCH};
#[test]
fn utc_conversion_handles_epoch_leap_days_and_native_rtc_range() -> io::Result<()> {
    let epoch = utc_timestamp_at(UNIX_EPOCH)?;
    assert_eq!(
        (
            epoch.year,
            epoch.month,
            epoch.day,
            epoch.hour,
            epoch.minute,
            epoch.second
        ),
        (1970, 1, 1, 0, 0, 0)
    );
    for (seconds, expected) in [
        (946684800, (2000, 1, 1)),
        (951782400, (2000, 2, 29)),
        (1709164800, (2024, 2, 29)),
        (4102358400, (2099, 12, 31)),
    ] {
        let stamp =
            utc_timestamp_at(UNIX_EPOCH + Duration::from_secs(seconds + 12 * 3600 + 34 * 60 + 56))?;
        assert_eq!((stamp.year, stamp.month, stamp.day), expected);
        assert_eq!((stamp.hour, stamp.minute, stamp.second), (12, 34, 56));
    }
    assert!(utc_timestamp_at(UNIX_EPOCH - Duration::from_secs(1)).is_err());
    Ok(())
}

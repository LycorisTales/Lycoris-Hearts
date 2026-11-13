use super::*;

struct NoQuery;
impl EventAssets for NoQuery {
    fn native_ground_height(
        &mut self,
        _: Option<u32>,
        _: [f32; 3],
    ) -> io::Result<Option<super::super::fall_ground::NativeHeight>> {
        panic!("disabled/null native GetHeight must not query cached RLF geometry")
    }
    fn prepared_ground_admission(&mut self, _: GroundBinding) -> io::Result<GroundAdmission> {
        Ok(GroundAdmission::Absent)
    }
}
fn cache(rejected: bool) -> BackgroundQueryState {
    let mut payload = BackgroundPayload::reset(rejected);
    payload.words_1430_145f[0] = 0x0500_0003;
    payload.words_1430_145f[7] = 0x1234_5678;
    BackgroundQueryState {
        payload: Some(payload),
        source: None,
    }
}

#[test]
fn disabled_and_null_rlf_preserve_old_query_instead_of_reading_cached_geometry() -> io::Result<()> {
    for disabled in [true, false] {
        let mut assets = NoQuery;
        let resource = super::super::MapResource {
            map: 241,
            serial: 9,
            disk: None,
        };
        let binding = GroundBinding {
            resource: Some(resource),
            status: if disabled { 0 } else { 0x40 },
        };
        for rejected in [false, true] {
            let old = cache(rejected);
            let mut query =
                AssetGround::with_background_query(&mut assets, Some(241), binding, old.clone());
            let result = query.battle_height([12.0, -160.0, 3.0])?;
            assert_eq!(query.background_query(), Some(&old));
            if rejected {
                assert_eq!(result, BattleHeight::MISS);
            } else {
                assert_eq!(
                    result.height, -160.0,
                    "native early return is the probe's Y"
                );
                assert!(result.accepted);
                assert_eq!(result.payload, old.payload.unwrap().words_1430_145f);
            }
        }
    }
    Ok(())
}

/// A provider that holds slot 0's landscape but cannot qualify it (an
/// unprepared or mismatched archive). The height query has no such step, so
/// the query keeps the provider's landscape and the reason is kept for the
/// caller instead of turning into "no terrain" silently.
struct UnqualifiedGround;
impl EventAssets for UnqualifiedGround {
    fn has_landscape(&mut self, _: u32) -> bool {
        true
    }
    fn prepared_ground_admission(&mut self, _: GroundBinding) -> io::Result<GroundAdmission> {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Fall native ground archive metadata is unprepared",
        ))
    }
}

#[test]
fn unqualified_ground_keeps_the_provider_landscape_and_states_why() {
    let mut assets = UnqualifiedGround;
    let binding = GroundBinding {
        resource: Some(super::super::MapResource {
            map: 241,
            serial: 9,
            disk: None,
        }),
        status: 0x40,
    };
    let query = AssetGround::with_background_query(&mut assets, Some(241), binding, cache(false));
    assert!(query.landscape());
    let fault = query.admission_fault().unwrap_or_default();
    assert!(fault.contains("metadata is unprepared"));
    let mut qualified = NoQuery;
    let query =
        AssetGround::with_background_query(&mut qualified, Some(241), binding, cache(false));
    assert_eq!(query.admission_fault(), None);
}

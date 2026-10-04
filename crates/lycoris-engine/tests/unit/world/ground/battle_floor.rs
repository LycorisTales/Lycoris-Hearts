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

#[test]
fn disabled_getheight_does_not_fabricate_initialized_rejection_memory() {
    let mut assets = NoQuery;
    let mut query = AssetGround::with_background_query(
        &mut assets,
        None,
        GroundBinding {
            resource: None,
            status: 0,
        },
        BackgroundQueryState::default(),
    );
    assert_eq!(
        query.battle_height([0.0; 3]).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        query.background_query(),
        Some(&BackgroundQueryState::default())
    );
}

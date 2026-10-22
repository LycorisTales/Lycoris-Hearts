use super::*;

#[test]
fn ids_use_the_manager_count_and_toc_mapping() {
    assert_eq!(resolve_movie(0), Ok(MovieSelection::NoOp));
    assert!(matches!(
        resolve_movie(1),
        Ok(MovieSelection::File(MovieDescriptor {
            disk_index: DiskIndex(8),
            width: 640,
            height: 448,
            ..
        }))
    ));
    assert!(matches!(
        resolve_movie(7),
        Ok(MovieSelection::File(MovieDescriptor {
            disk_index: DiskIndex(14),
            ..
        }))
    ));
    assert!(matches!(
        resolve_movie(10),
        Ok(MovieSelection::File(MovieDescriptor {
            disk_index: DiskIndex(17),
            ..
        }))
    ));
    assert_eq!(
        resolve_movie(11),
        Err(MovieIdError {
            requested: 11,
            count: 10
        })
    );
}

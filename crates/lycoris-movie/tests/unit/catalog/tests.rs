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

#[test]
fn descriptor_reproduces_the_installed_movie_row() -> Result<(), MovieIdError> {
    let MovieSelection::File(row) = resolve_movie(5)? else {
        panic!("nonzero installed movie must resolve to a file");
    };
    assert_eq!((row.width, row.height), (640, 448));
    assert_eq!((row.scale_x, row.scale_y), (0.9, 1.0));
    assert_eq!(row.table_value_18, 100);
    assert!(row.install_decode_callback);
    assert!(row.skippable);
    Ok(())
}

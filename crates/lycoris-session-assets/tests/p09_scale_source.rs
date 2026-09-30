//! Bounded original USA Command32 Scale source census.
use lycoris_engine::commands::DecodedCommand;
use lycoris_formats::{evd, source};
use lycoris_session_assets::EventFiles;
use std::{io, path::PathBuf};

fn source_path() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from)
}

#[test]
fn original_usa_command32_scale_source_census() -> io::Result<()> {
    let Some(path) = source_path() else {
        println!("skipped: USA source unavailable");
        return Ok(());
    };
    let source = source::open_source(&path, source::DEFAULT_READ_LIMIT)?;
    let mut files = EventFiles::load(source.as_ref())?;
    let file_count = files.file_count(false)?;
    let mut commands = 0usize;
    let mut scale_play = 0usize;
    let mut scale_stop = 0usize;
    let mut scale_dynamic = 0usize;
    let mut examples = Vec::new();
    for file in 0..file_count.min(2048) {
        for script in files
            .scripts(source.as_ref(), false, file as u32)?
            .into_iter()
            .take(64)
        {
            let Some(bytes) =
                files.script_payload(source.as_ref(), false, file as u32, script as u32)?
            else {
                continue;
            };
            let parsed = evd::Script::parse_slice(&bytes, 32 * 1024 * 1024, 65_536)?;
            let mut at = evd::ENTRY_OFFSET;
            while at + 4 <= parsed.payload().len() {
                let Ok(instruction) = parsed.script.instruction(at) else {
                    break;
                };
                if instruction.opcode() == 0x32 {
                    let command = DecodedCommand::from_instruction(&instruction)?;
                    commands += 1;
                    let target_words = usize::from(command.argument & 1 != 0);
                    if let (Some(&control), Some(&duration)) = (
                        command.operands.get(target_words),
                        command.operands.get(target_words + 1),
                    ) {
                        let dynamic = command.argument & 0x10 != 0;
                        let negative = (duration as i32) < 0;
                        let scale = if dynamic {
                            control & 0xc00 != 0
                        } else if negative {
                            control & 0x400 != 0
                        } else {
                            control & 0x800 != 0
                        };
                        if scale {
                            if dynamic {
                                scale_dynamic += 1;
                            } else if negative {
                                scale_stop += 1;
                            } else {
                                scale_play += 1;
                            }
                            if examples.len() < 16 {
                                examples.push((
                                    file,
                                    script,
                                    at,
                                    command.argument,
                                    control,
                                    duration,
                                    command.operands.clone(),
                                ));
                            }
                        }
                    }
                }
                at = instruction.next_offset();
            }
        }
    }
    println!(
        "USA Command32 bounded census: files={file_count} commands={commands} scale_play={scale_play} scale_stop={scale_stop} scale_dynamic={scale_dynamic} examples={examples:?}"
    );
    assert_eq!(commands, 6176, "original USA Command32 source count");
    assert_eq!((scale_play, scale_stop, scale_dynamic), (39, 0, 0));
    assert!(
        examples
            .iter()
            .any(|(file, script, at, _, control, duration, _)| (
                *file, *script, *at, *control, *duration
            ) == (416, 16, 12344, 3072, 60))
    );
    Ok(())
}

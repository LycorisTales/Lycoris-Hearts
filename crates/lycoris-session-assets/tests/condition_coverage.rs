//! Source-data gate: every condition form the USA disc uses is either answered
//! by the engine or named in `condition_census::EXCEPTIONS` with its reason.
//!
//! Set `LYCORIS_CONDITION_CENSUS_OUT` to a file path to also write the full
//! per-form census (TSV) there.
use lycoris_engine::condition_census::{self, ConditionForm};
use lycoris_session_assets::condition_census::{ConditionSource, walk};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::PathBuf,
};

fn source() -> io::Result<Option<Box<dyn lycoris_formats::source::AssetSource>>> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from) else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(None);
    };
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH does not exist");
        return Ok(None);
    }
    lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
        .map(Some)
}

#[derive(Default)]
struct Usage {
    sites: usize,
    debug_only: usize,
    sources: BTreeSet<ConditionSource>,
}

impl Usage {
    /// Lowest disk-186 event file, the story-order proxy.
    fn first_event(&self) -> Option<u32> {
        self.sources
            .iter()
            .filter_map(ConditionSource::event_file)
            .filter(|(high, _)| !high)
            .map(|(_, file)| file)
            .min()
    }
    fn maps(&self) -> BTreeSet<u32> {
        self.sources
            .iter()
            .filter_map(ConditionSource::map)
            .collect()
    }
    fn events(&self) -> BTreeSet<(bool, u32)> {
        self.sources
            .iter()
            .filter_map(ConditionSource::event_file)
            .collect()
    }
    fn entities(&self) -> BTreeSet<u32> {
        self.sources
            .iter()
            .filter_map(ConditionSource::entity)
            .collect()
    }
    fn persons(&self) -> BTreeSet<u32> {
        self.sources
            .iter()
            .filter_map(ConditionSource::person)
            .collect()
    }
    fn selections(&self) -> usize {
        self.sources
            .iter()
            .filter(|source| matches!(source, ConditionSource::ScheduleSelect { .. }))
            .count()
    }
}

fn list<T: std::fmt::Display>(items: impl IntoIterator<Item = T>, limit: usize) -> String {
    let items: Vec<String> = items.into_iter().map(|item| item.to_string()).collect();
    let more = items.len().saturating_sub(limit);
    let mut text = items.into_iter().take(limit).collect::<Vec<_>>().join(",");
    if more != 0 {
        text.push_str(&format!(",+{more}"));
    }
    text
}

#[test]
fn every_used_condition_form_is_owned_or_excepted() -> io::Result<()> {
    let Some(source) = source()? else {
        return Ok(());
    };
    let census = walk(source.as_ref())?;
    let mut forms: BTreeMap<ConditionForm, Usage> = BTreeMap::new();
    let mut references: BTreeMap<&'static str, Usage> = BTreeMap::new();
    for row in &census.conditions {
        let usage = forms.entry(row.site.form()).or_default();
        usage.sites += 1;
        usage.debug_only += usize::from(row.site.debug_only);
        usage.sources.insert(row.source);
        for number in condition_census::character_references(row.site.id, row.site.operand) {
            let usage = references
                .entry(condition_census::reference_class(number))
                .or_default();
            usage.sites += 1;
            usage.debug_only += usize::from(row.site.debug_only);
            usage.sources.insert(row.source);
        }
    }
    let unowned: Vec<_> = forms
        .iter()
        .filter(|(form, _)| condition_census::ownership(**form).is_err())
        .collect();
    println!(
        "{} event scripts, {} map scripts in {} maps, {} action scripts, {} schedule scripts, {} message containers: {} conditions, {} forms used, {} owned, {} unowned, {} read failures",
        census.event_scripts,
        census.map_scripts,
        census.maps,
        census.action_scripts,
        census.schedule_scripts,
        census.message_containers,
        census.conditions.len(),
        forms.len(),
        forms.len() - unowned.len(),
        unowned.len(),
        census.failures.len(),
    );
    if let Some(path) = std::env::var_os("LYCORIS_CONDITION_CENSUS_OUT") {
        let mut text = String::from(
            "form\tlabel\towned\tsites\tdebug_only\tfirst_event_186\tevents\tmaps\taction_entities\tschedule_persons\tschedule_selects\n",
        );
        for (form, usage) in &forms {
            text.push_str(&format!(
                "{:02x}:{:x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                form.base,
                form.path,
                form.label(),
                condition_census::ownership(*form)
                    .map_or_else(|why| why.to_owned(), |()| "yes".to_owned()),
                usage.sites,
                usage.debug_only,
                usage
                    .first_event()
                    .map_or("-".to_owned(), |file| file.to_string()),
                list(
                    usage
                        .events()
                        .into_iter()
                        .map(|(high, file)| format!("{}{file}", if high { "h" } else { "" })),
                    12
                ),
                list(usage.maps(), 12),
                list(usage.entities(), 12),
                list(usage.persons(), 12),
                usage.selections(),
            ));
        }
        for (class, usage) in &references {
            text.push_str(&format!(
                "#reference\t{class}\t{}\t{}\t{}\t{}\n",
                usage.sites,
                usage
                    .first_event()
                    .map_or("-".to_owned(), |file| file.to_string()),
                list(usage.maps(), 12),
                list(usage.sources.iter(), 8),
            ));
        }
        for failure in &census.failures {
            text.push_str(&format!("#failure\t{failure}\n"));
        }
        std::fs::write(path, text)?;
    }
    if let Some(path) = std::env::var_os("LYCORIS_CONDITION_CENSUS_SITES") {
        let mut text = String::from("source\tcarrier\toffset\tid\tword0\tword1\tdebug_only\n");
        for row in &census.conditions {
            text.push_str(&format!(
                "{}\t{:?}\t{}\t{:#04x}\t{:#010x}\t{:#010x}\t{}\n",
                row.source,
                row.site.carrier,
                row.site.offset,
                row.site.id,
                row.site.operand as u32,
                (row.site.operand >> 32) as u32,
                row.site.debug_only
            ));
        }
        std::fs::write(path, text)?;
    }
    let mut problems = Vec::new();
    for (form, usage) in &unowned {
        if !condition_census::EXCEPTIONS
            .iter()
            .any(|exception| exception.form == **form)
        {
            problems.push(format!(
                "unowned {} [{}]: {} sites, first event {:?}, sources {}",
                form.label(),
                condition_census::ownership(**form)
                    .err()
                    .unwrap_or_default(),
                usage.sites,
                usage.first_event(),
                list(usage.sources.iter(), 6),
            ));
        }
    }
    for exception in condition_census::EXCEPTIONS {
        if condition_census::ownership(exception.form).is_ok() {
            problems.push(format!(
                "stale exception {}: the form is owned now",
                exception.form.label()
            ));
        } else if !forms.contains_key(&exception.form) {
            problems.push(format!(
                "stale exception {}: no shipped data uses it",
                exception.form.label()
            ));
        }
    }
    // A member that cannot be walked would hide its conditions.
    for failure in &census.failures {
        problems.push(format!("read failure: {failure}"));
    }
    assert!(
        problems.is_empty(),
        "condition coverage gate:\n{}",
        problems.join("\n")
    );
    Ok(())
}

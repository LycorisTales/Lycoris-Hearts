//! Registration checks for the workspace's consolidated integration suites.
//! Shared as a test-only source module, with no production dependency.

use std::{collections::BTreeSet, fs, io, path::Path};

/// `autotests = false` must never make an unregistered test file disappear.
/// Check both Cargo's explicit standalone targets and the suite's module list.
pub fn verify(manifest_dir: &str, suite: &str, separate: &[&str]) -> io::Result<()> {
    let root = Path::new(manifest_dir);
    let tests = root.join("tests");
    let mut discovered = BTreeSet::new();
    for entry in fs::read_dir(&tests)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_file() && path.extension().is_some_and(|ext| ext == "rs") && name != suite {
            discovered.insert(name);
        } else if path.is_dir() && path.join("main.rs").is_file() {
            discovered.insert(format!("{name}/main.rs"));
        }
    }
    let modules = module_paths(&fs::read_to_string(tests.join(suite))?)?;
    let registered: BTreeSet<String> = modules
        .iter()
        .map(String::as_str)
        .chain(separate.iter().copied())
        .map(str::to_owned)
        .collect();
    if registered.len() != modules.len() + separate.len() {
        return Err(io::Error::other(
            "a test source is registered more than once",
        ));
    }
    if discovered != registered {
        return Err(io::Error::other(format!(
            "test registration differs: unregistered {:?}; missing files {:?}. Add the module to tests/{suite} or an explicit isolated target",
            discovered.difference(&registered).collect::<Vec<_>>(),
            registered.difference(&discovered).collect::<Vec<_>>(),
        )));
    }

    // All owned test-target declarations use explicit paths. Parsing only these
    // string assignments keeps the guard independent of a new TOML dependency.
    let manifest = fs::read_to_string(root.join("Cargo.toml"))?;
    let mut package = false;
    let mut target: Option<(Option<String>, Option<String>)> = None;
    let mut autodiscovery_disabled = false;
    let mut configured = Vec::new();
    for raw in manifest.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            if let Some(declaration) = target.take() {
                configured.push(finish_target(declaration)?);
            }
            package = line == "[package]";
            if line == "[[test]]" {
                target = Some((None, None));
            }
            continue;
        }
        if package && line == "autotests = false" {
            autodiscovery_disabled = true;
        }
        if !line.is_empty()
            && let Some((name, path)) = &mut target
        {
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| io::Error::other("invalid test-target assignment"))?;
            let value = value
                .trim()
                .strip_prefix('"')
                .and_then(|text| text.strip_suffix('"'))
                .filter(|text| !text.is_empty() && !text.contains(['"', '\\']))
                .ok_or_else(|| {
                    io::Error::other(
                        "test targets support only explicit quoted name/path assignments",
                    )
                })?;
            let field = match key.trim() {
                "name" => name,
                "path" => path,
                other => {
                    return Err(io::Error::other(format!(
                        "unsupported [[test]] property {other}: do not silently disable or feature-gate a suite"
                    )));
                }
            };
            if field.replace(value.to_owned()).is_some() {
                return Err(io::Error::other("duplicate test-target assignment"));
            }
        }
    }
    if let Some(declaration) = target {
        configured.push(finish_target(declaration)?);
    }
    if !autodiscovery_disabled {
        return Err(io::Error::other(
            "consolidated suites require [package] autotests = false",
        ));
    }
    let expected: BTreeSet<String> = std::iter::once(suite)
        .chain(separate.iter().copied())
        .map(str::to_owned)
        .collect();
    let actual: BTreeSet<String> = configured.iter().cloned().collect();
    if actual != expected || actual.len() != configured.len() {
        return Err(io::Error::other(format!(
            "Cargo test targets differ: expected {expected:?}, got {configured:?}"
        )));
    }
    Ok(())
}

/// Suites use plain, unconditional module declarations so rustfmt follows
/// every source file. Read those declarations instead of a duplicate registry.
fn module_paths(source: &str) -> io::Result<Vec<String>> {
    let mut result = Vec::new();
    let mut attributes = Vec::new();
    for raw in source.lines() {
        let line = raw.split("//").next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#[") {
            attributes.push(line);
            continue;
        }
        if let Some(name) = line
            .strip_prefix("mod ")
            .and_then(|text| text.strip_suffix(';'))
        {
            if name == "common" || name == "test_support" {
                attributes.clear();
                continue;
            }
            let path = match attributes.as_slice() {
                [] => format!("{name}.rs"),
                [attribute] => attribute.strip_prefix("#[path = \"").and_then(|text| text.strip_suffix("\"]"))
                    .ok_or_else(|| io::Error::other("suite modules support only unconditional declarations or an explicit #[path]"))?.to_owned(),
                _ => return Err(io::Error::other("do not silently cfg-gate a suite module")),
            };
            result.push(path);
        }
        attributes.clear();
    }
    Ok(result)
}

fn finish_target((name, path): (Option<String>, Option<String>)) -> io::Result<String> {
    let name = name.ok_or_else(|| io::Error::other("every [[test]] needs an explicit name"))?;
    let path = path.ok_or_else(|| {
        io::Error::other(
            "every [[test]] needs an explicit path; inferred paths can duplicate suite modules",
        )
    })?;
    let relative = path
        .strip_prefix("tests/")
        .ok_or_else(|| io::Error::other("test target paths must name files under tests/"))?;
    let expected_name = Path::new(relative)
        .file_stem()
        .and_then(|part| part.to_str());
    if expected_name != Some(name.as_str()) {
        return Err(io::Error::other(
            "test target name must match its explicit source stem so module-filter recipes stay valid",
        ));
    }
    Ok(relative.to_owned())
}

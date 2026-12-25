//! Identity of the sources behind the numbers. The build script records the
//! digest and the runner compares it with the checkout, so a stale binary
//! cannot pass for the current code. Both include this file.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// This crate and the workspace crates it links, by folder name.
fn crates(root: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut todo = vec!["bench".to_owned()];
    while let Some(name) = todo.pop() {
        let manifest = root.join("crates").join(&name).join("Cargo.toml");
        let Ok(manifest) = fs::read_to_string(manifest) else {
            continue;
        };
        if found.insert(name) {
            todo.extend(manifest.lines().filter_map(|line| {
                let name = line.strip_prefix("spoke-")?;
                let end = name.find(|c: char| c != '-' && !c.is_ascii_alphanumeric());
                Some(name[..end.unwrap_or(name.len())].to_owned())
            }));
        }
    }
    found
}

/// Files and folders of this workspace that end up in the binary.
pub fn inputs(root: &Path) -> Vec<PathBuf> {
    let mut inputs = ["Cargo.toml", "Cargo.lock", "fixtures"]
        .map(|n| root.join(n))
        .to_vec();
    for name in crates(root) {
        let dir = root.join("crates").join(name);
        inputs.extend(["Cargo.toml", "build.rs", "src"].map(|n| dir.join(n)));
    }
    inputs.retain(|path| path.exists());
    inputs
}

fn walk(path: PathBuf, files: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            walk(entry.path(), files);
        }
    } else {
        files.push(path);
    }
}

/// FNV-1a over the relative name and the bytes of every input.
pub fn digest(root: &Path) -> String {
    let mut files = vec![];
    for input in inputs(root) {
        walk(input, &mut files);
    }
    files.sort();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for file in files {
        let name = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        for byte in name
            .bytes()
            .chain([0xff])
            .chain(fs::read(&file).unwrap_or_default())
        {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

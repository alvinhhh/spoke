//! The installed Codex program.

use super::{Error, Result};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

/// The Codex program the user chose.
#[derive(Clone, Debug)]
pub struct Program(PathBuf);

impl Program {
    /// Accept the absolute path of a native program.
    ///
    /// Links are followed once, here. Nothing is searched for on `PATH`.
    /// Scripts are refused, including the one npm installs, because an
    /// interpreter would run them. The system also hands files it does not
    /// recognize to a shell. This does not check who published the program.
    pub fn new(path: &Path) -> Result<Self> {
        if !cfg!(any(target_os = "macos", target_os = "linux")) {
            return Err(Error::UnsupportedPlatform);
        }
        if !path.is_absolute() {
            return Err(Error::InvalidProgram);
        }
        read_header(path)
            .ok()
            .filter(|(_, header)| native(header))
            .map(|(path, _)| Self(path))
            .ok_or(Error::InvalidProgram)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

type Header = [u8; 20];

fn read_header(path: &Path) -> std::io::Result<(PathBuf, Header)> {
    let path = path.canonicalize()?;
    // Opening a pipe or device could block, so look before opening.
    if !fs::metadata(&path)?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut header = Header::default();
    File::open(&path)?.read_exact(&mut header)?;
    Ok((path, header))
}

/// Whether this is the start of an executable for this system.
fn native(header: &Header) -> bool {
    if cfg!(target_os = "macos") {
        // A 64-bit Mach-O executable, or a universal file of up to eight.
        // Java classes share the second signature but have larger numbers.
        header.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) && header[12..16] == [2, 0, 0, 0]
            || header.starts_with(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0])
                && (1..=8).contains(&header[7])
    } else {
        // A 64-bit ELF executable for this processor.
        let machine = match std::env::consts::ARCH {
            "x86_64" => 62,
            "aarch64" => 183,
            _ => return false,
        };
        header.starts_with(b"\x7fELF\x02\x01")
            && matches!(header[16..18], [2 | 3, 0])
            && header[18..20] == [machine, 0]
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn accepts_a_native_program_and_follows_links() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("codex");
        let real = std::env::current_exe().unwrap();
        symlink(&real, &link).unwrap();
        let program = Program::new(&link).unwrap();
        assert_eq!(program.path(), real.canonicalize().unwrap());
    }

    #[test]
    fn refuses_scripts_and_anything_else_a_shell_could_run() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::env::current_exe().unwrap();
        for (name, content) in [
            ("shell", "#!/bin/sh\nexec codex \"$@\"\n"),
            ("codex.js", "#!/usr/bin/env node\nimport 'node:fs';\n"),
            ("bare", "touch /tmp/never && exec codex app-server\n"),
            ("codex.cmd", "@echo off\r\ncodex.exe %*\r\nrem padding\r\n"),
            ("java", "\u{0}\u{0}\u{0}\u{0}a class file, more or less"),
            ("short", "\x7fELF"),
            ("empty", ""),
        ] {
            let path = dir.path().join(name);
            fs::write(&path, content).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                Program::new(&path).err(),
                Some(Error::InvalidProgram),
                "{name}"
            );
            // Naming a script through a link changes nothing.
            let link = dir.path().join(format!("{name}-link"));
            symlink(&path, &link).unwrap();
            assert_eq!(
                Program::new(&link).err(),
                Some(Error::InvalidProgram),
                "{name}"
            );
        }
        for path in [
            Path::new("codex"),
            Path::new("./codex"),
            Path::new(""),
            dir.path(),
            &dir.path().join("missing"),
            &real.join("inside-a-file"),
        ] {
            assert_eq!(
                Program::new(path).err(),
                Some(Error::InvalidProgram),
                "{path:?}"
            );
        }
    }

    #[test]
    fn refuses_libraries_and_programs_for_other_systems() {
        let mut header = Header::default();
        fs::File::open(std::env::current_exe().unwrap())
            .unwrap()
            .read_exact(&mut header)
            .unwrap();
        assert!(native(&header));
        let kind = if cfg!(target_os = "macos") { 12 } else { 16 };
        header[kind] = 6;
        assert!(!native(&header), "not an executable");
        for other in [
            b"MZ\x90\x00\x03\x00\x00\x00\x04\x00\x00\x00\xff\xff\x00\x00\xb8\x00\x00\x00",
            b"\xca\xfe\xba\xbe\x00\x00\x00\x3d\x00\x22\x0a\x00\x02\x00\x03\x07\x00\x04\x0c\x00",
        ] {
            assert!(!native(other));
        }
    }
}

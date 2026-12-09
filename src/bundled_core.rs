// SPDX-License-Identifier: AGPL-3.0-or-later
//! Verified upstream executable. Extraction is lazy: external-controller,
//! demo and plain builds need no core cache and never download a binary.
use std::{io, path::PathBuf};

#[cfg(feature = "bundled-core")]
pub const VERSION: Option<&str> = Some(env!("TCLASH_CORE_VERSION"));
#[cfg(not(feature = "bundled-core"))]
pub const VERSION: Option<&str> = None;

#[cfg(not(feature = "bundled-core"))]
pub fn materialize() -> io::Result<Option<PathBuf>> {
    Ok(None)
}

#[cfg(feature = "bundled-core")]
pub fn materialize() -> io::Result<Option<PathBuf>> {
    use std::{env, path::Path};
    #[cfg(windows)]
    const HOME: &str = "LOCALAPPDATA";
    #[cfg(not(windows))]
    const HOME: &str = "HOME";
    let home = env::var_os(HOME)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            io::Error::other(format!("{HOME} must name an absolute private directory"))
        })?;
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let filename = format!("mihomo-{}{ext}", env!("TCLASH_CORE_SHA256"));
    install(
        &home.join(".tclash-cores"),
        Path::new(&filename),
        include_bytes!(concat!(env!("OUT_DIR"), "/mihomo.bin")),
    )
    .map(Some)
}

#[cfg(any(feature = "bundled-core", test))]
fn install(dir: &std::path::Path, name: &std::path::Path, bytes: &[u8]) -> io::Result<PathBuf> {
    use std::{fs, io::Write};
    use tempfile::NamedTempFile;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let md = fs::symlink_metadata(dir)?;
    if !md.is_dir() || is_link(&md) || !private(&md) {
        return Err(io::Error::other(format!(
            "not a private core directory: {}",
            dir.display()
        )));
    }

    let dest = dir.join(name);
    match verify(&dest, bytes) {
        Ok(()) => return Ok(dest),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o500))?;
    }
    tmp.as_file().sync_all()?;
    match tmp.persist_noclobber(&dest) {
        Ok(_) => {}
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => verify(&dest, bytes)?,
        Err(e) => return Err(e.error),
    }
    Ok(dest)
}

#[cfg(any(feature = "bundled-core", test))]
fn private(md: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments, allocations, or preconditions.
        md.uid() == unsafe { libc::geteuid() } && md.mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        true
    } // Inherit the user's LocalAppData ACL on Windows.
}

#[cfg(any(feature = "bundled-core", test))]
fn is_link(md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        md.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT (incl. junctions)
    }
    #[cfg(not(windows))]
    {
        md.file_type().is_symlink()
    }
}

#[cfg(any(feature = "bundled-core", test))]
fn verify(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    use std::{fs, io::Read};
    let bad = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "untrusted or damaged cached core: {}; remove it before retrying",
                path.display()
            ),
        )
    };
    let md = fs::symlink_metadata(path)?;
    if !md.is_file() || is_link(&md) || !private(&md) || md.len() != bytes.len() as u64 {
        return Err(bad());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if md.permissions().mode() & 0o700 != 0o500 {
            return Err(bad());
        }
    }
    let mut file = fs::File::open(path)?;
    let mut buffer = [0u8; 32768];
    for expected in bytes.chunks(buffer.len()) {
        let chunk = &mut buffer[..expected.len()];
        file.read_exact(chunk)?;
        if chunk != expected {
            return Err(bad());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};
    #[test]
    fn idempotent_and_rejects_corruption() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        let name = Path::new("mihomo");
        let p = install(&dir, name, b"core").unwrap();
        assert_eq!(p, install(&dir, name, b"core").unwrap());
        assert!(install(&dir, name, b"fake").is_err());
        assert_eq!(fs::read(p).unwrap(), b"core");
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_dir_or_file() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("private");
        symlink(root.path(), &dir).unwrap();
        assert!(install(&dir, Path::new("core"), b"abc").is_err());
        let safe = root.path().join("safe");
        let p = install(&safe, Path::new("one"), b"abc").unwrap();
        symlink(&p, safe.join("two")).unwrap();
        assert!(install(&safe, Path::new("two"), b"abc").is_err());
    }
}

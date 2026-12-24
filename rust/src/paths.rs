use anyhow::{Context, Result, bail};
use percent_encoding::percent_decode_str;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

/// Reserved only at the root of a shNAS file namespace. A user's `.env` or
/// `project/.uploads` remains an ordinary file or directory.
pub const RESERVED_SCOPE_COMPONENTS: &[&str] =
    &[".trash", ".versions", ".uploads", ".thumbs", ".previews", ".shnas-sync-state", ".zfs", ".shnas-vault"];

/// Encrypted folders have no path on the server. The web app used to show them under this
/// address and a dropped file could be stored there unencrypted.
pub fn former_vault_address(raw: &str) -> bool {
    let Ok(decoded) = decode_path(raw) else { return false };
    let mut parts = decoded.split('/').filter(|part| !part.is_empty() && *part != ".");
    parts.next() == Some("__shnas_secure_folder__") && parts.next().is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
}

pub fn reserved_scope_path(path: &Path) -> bool {
    let mut first = true;
    for part in path.components() {
        match part {
            Component::Normal(name) => {
                if let Some(name) = name.to_str() {
                    if first && RESERVED_SCOPE_COMPONENTS.contains(&name) {
                        return true;
                    }
                    // Exact legacy/direct writer staging formats may occur in
                    // a destination directory. Do not reserve arbitrary dots.
                    let staging =
                        name.strip_prefix('.').and_then(|s| s.rsplit_once('.')).is_some_and(|(stem, suffix)| {
                            matches!(suffix, "part" | "copy")
                                && stem.rsplit_once('.').is_some_and(|(_, token)| {
                                    token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())
                                })
                        });
                    let dav = name.strip_prefix(".dav-").is_some_and(|s| {
                        s.len() == 22 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    });
                    if staging || dav {
                        return true;
                    }
                }
                first = false;
            }
            Component::CurDir => {}
            _ => return true,
        }
    }
    false
}

/// Public file APIs use this boundary. Dedicated trash/version/staging code
/// continues to use safe_path after checking its own opaque resource ID.
pub fn user_path(root: &Path, raw: &str) -> Result<PathBuf> {
    let decoded = decode_path(raw)?;
    if reserved_scope_path(Path::new(&decoded)) {
        bail!("reserved-path")
    }
    let candidate = safe_path(root, raw)?;
    let canonical_root = fs::canonicalize(root)?;
    let mut ancestor = candidate.as_path();
    while !ancestor.exists() {
        ancestor = ancestor.parent().context("invalid-path")?;
    }
    let canonical = fs::canonicalize(ancestor)?;
    let relative = canonical.strip_prefix(&canonical_root).context("path-outside-root")?;
    if reserved_scope_path(relative) {
        bail!("reserved-path")
    }
    Ok(candidate)
}

/// Like `user_path` for a name that comes from the file system or the database and not from an address.
/// `100%25.txt` is then the file with exactly that name.
pub fn known_path(root: &Path, name: &str) -> Result<PathBuf> {
    user_path(root, &literal(name))
}

/// The way to write a name for functions that decode what they are given.
pub fn literal(name: &str) -> String {
    name.replace('%', "%25")
}

pub fn decode_path(raw: &str) -> Result<String> {
    Ok(percent_decode_str(raw).decode_utf8().context("invalid-percent-encoding")?.replace('\\', "/"))
}

pub fn safe_path(root: &Path, raw: &str) -> Result<PathBuf> {
    let decoded = decode_path(raw)?;
    if decoded.contains('\0') {
        bail!("invalid-path");
    }
    let rel = Path::new(&decoded);
    if rel.is_absolute() {
        bail!("invalid-path");
    }
    for c in rel.components() {
        match c {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => bail!("invalid-path"),
            _ => {}
        }
    }
    let root = fs::canonicalize(root).or_else(|_| {
        fs::create_dir_all(root)?;
        fs::canonicalize(root)
    })?;
    let mut candidate = root.clone();
    for c in rel.components() {
        match c {
            Component::Normal(part) => candidate.push(part),
            Component::CurDir => {}
            _ => bail!("invalid-path"),
        }
    }
    // Canonicalize the nearest existing ancestor and require it to remain under root.
    let mut ancestor = candidate.as_path();
    while !ancestor.exists() {
        ancestor = ancestor.parent().ok_or_else(|| anyhow::anyhow!("invalid-path"))?;
    }
    let canon = fs::canonicalize(ancestor)?;
    if canon != root && !canon.starts_with(&root) {
        bail!("path-outside-root");
    }
    Ok(candidate)
}

pub fn valid_name(name: &str) -> Result<&str> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains('/') || name.contains('\\') || name.contains('\0')
    {
        bail!("invalid-name");
    }
    Ok(name)
}

/// Create a user directory tree relative to an already opened namespace.
/// No component is followed through a symlink, including a component replaced
/// between the existence check and mkdir. The returned list contains only
/// directories created by this call, for ownership/audit registration.
pub fn create_user_directories(root: &Path, raw: &str, mode: u32) -> Result<Vec<PathBuf>> {
    use std::{
        ffi::CString,
        io,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{MetadataExt, OpenOptionsExt},
            },
        },
    };
    let decoded = decode_path(raw)?;
    let relative = Path::new(&decoded);
    if reserved_scope_path(relative) || decoded.contains('\0') || relative.components().count() > 256 {
        bail!("invalid-path")
    }
    let canonical = fs::canonicalize(root)?;
    let mut directory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&canonical)?;
    let root_identity = directory.metadata()?;
    let mut current = canonical.clone();
    let mut created = Vec::new();
    for component in relative.components() {
        let name = match component {
            Component::Normal(name) => name,
            Component::CurDir => continue,
            _ => bail!("invalid-path"),
        };
        let name_c = CString::new(name.as_bytes())?;
        current.push(name);
        let open = || unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        let mut descriptor = open();
        let mut created_here = false;
        if descriptor < 0 {
            if io::Error::last_os_error().kind() != io::ErrorKind::NotFound {
                bail!("invalid-directory")
            }
            let made = unsafe { libc::mkdirat(directory.as_raw_fd(), name_c.as_ptr(), mode as libc::mode_t) };
            if made != 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
                return Err(io::Error::last_os_error().into());
            }
            descriptor = open();
            if descriptor < 0 {
                bail!("invalid-directory")
            }
            created_here = made == 0;
        }
        let child = unsafe { fs::File::from_raw_fd(descriptor) };
        if created_here {
            directory.sync_all()?;
            created.push(current.clone());
        }
        directory = child;
    }
    let current_root = fs::metadata(root)?;
    if (current_root.dev(), current_root.ino()) != (root_identity.dev(), root_identity.ino()) {
        bail!("path-outside-root")
    }
    let held = directory.metadata()?;
    let actual = fs::symlink_metadata(&current)?;
    if actual.file_type().is_symlink() || (held.dev(), held.ino()) != (actual.dev(), actual.ino()) {
        bail!("path-outside-root")
    }
    Ok(created)
}

#[cfg(test)]
mod directory_creation_tests {
    use super::*;
    #[test]
    fn nested_creation_rejects_symlink_and_reserved_roots_without_touching_other_trees() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("root");
        let outside = temporary.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        assert!(create_user_directories(&root, "link/escaped", 0o770).is_err());
        assert!(!outside.join("escaped").exists());
        assert!(create_user_directories(&root, "%2eversions/hidden", 0o770).is_err());
        assert!(!root.join(".versions").exists());
        assert!(create_user_directories(&root, "../outside/escaped", 0o770).is_err());
        assert_eq!(create_user_directories(&root, "project/.uploads/nested", 0o770).unwrap().len(), 3);
        assert!(create_user_directories(&root, "project/.uploads/nested", 0o770).unwrap().is_empty());
        assert!(root.join("project/.uploads/nested").is_dir());
    }
}

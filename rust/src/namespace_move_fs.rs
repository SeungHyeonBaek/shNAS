//! Descriptor-relative copy and verification for a private migration target.
//! Final manifests are generated while the source is kernel read-only. No
//! function in this module deletes a source or follows a source symlink.

use super::*;
use std::{
    ffi::{CString, OsString},
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{FileTypeExt, MetadataExt},
        },
    },
};

const MANIFEST_LIMIT: usize = 64 * 1024 * 1024;
const XATTR_LIMIT: usize = 64 * 1024;
const COPY_CHUNK: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Kind {
    Directory,
    File,
    Hardlink,
    Symlink,
}
impl Kind {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::File => "file",
            Self::Hardlink => "hardlink",
            Self::Symlink => "symlink",
        }
    }
    fn regular(&self) -> bool {
        matches!(self, Self::File | Self::Hardlink)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Attributes {
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub mtime: i64,
    pub mtime_nsec: i64,
    pub xattrs: Vec<(Vec<u8>, Vec<u8>)>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Fingerprint {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub links: u64,
    pub ctime: i64,
    pub ctime_nsec: i64,
    pub mtime: i64,
    pub mtime_nsec: i64,
}
impl Fingerprint {
    pub(super) fn of(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            links: m.nlink(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Entry {
    pub path: Vec<u8>,
    pub kind: Kind,
    pub attributes: Attributes,
    pub fingerprint: Fingerprint,
    pub link: Option<Vec<u8>>,
    pub sha256: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Manifest {
    pub entries: Vec<Entry>,
    pub files: u64,
    pub bytes: u64,
}
impl Manifest {
    pub(super) fn digest(&self) -> Result<String> {
        // Device/inode/ctime change when copying. The recovery contract binds
        // names, byte content, hardlink topology and the preserved attributes.
        let mut hash = Sha256::new();
        hash.update(b"shnas/namespace-manifest/v1\0");
        let mut ordered = self.entries.iter().collect::<Vec<_>>();
        ordered.sort_by(|left, right| left.path.cmp(&right.path));
        for entry in ordered {
            let raw = serde_json::to_vec(&(
                &entry.path,
                &entry.kind,
                &entry.attributes,
                &entry.link,
                &entry.sha256,
                if entry.kind.regular() {
                    entry.fingerprint.len
                } else {
                    0
                },
            ))?;
            hash.update((raw.len() as u64).to_le_bytes());
            hash.update(raw);
        }
        Ok(hex::encode(hash.finalize()))
    }
}

pub(super) struct Root {
    file: File,
    dev: u64,
    btrfs: bool,
}
impl Root {
    pub(super) fn open(path: &Path, backend: BackendKind) -> Result<Self> {
        let file = native::checked_directory(path)?;
        let dev = file.metadata()?.dev();
        Ok(Self {
            file,
            dev,
            btrfs: backend == BackendKind::Btrfs,
        })
    }
    pub(super) fn metadata(&self) -> Result<fs::Metadata> {
        Ok(self.file.metadata()?)
    }
    pub(super) fn sync(&self) -> Result<()> {
        self.file.sync_all()?;
        Ok(())
    }
    fn open_at(&self, path: &[u8], flags: i32) -> Result<File> {
        valid_relative_bytes(path)?;
        if path.is_empty() {
            return Ok(self.file.try_clone()?);
        }
        #[repr(C)]
        struct OpenHow {
            flags: u64,
            mode: u64,
            resolve: u64,
        }
        // Linux openat2: BENEATH|NO_SYMLINKS|NO_MAGICLINKS|NO_XDEV. With
        // O_PATH|O_NOFOLLOW the final symlink itself may be inspected safely.
        // openat2 strictly rejects O_NONBLOCK together with O_PATH. Keep
        // metadata pins within O_PATH's allowed flag set; regular-file opens
        // still use O_NONBLOCK so a raced FIFO cannot block the worker.
        let nonblock = if flags & libc::O_PATH == 0 {
            libc::O_NONBLOCK
        } else {
            0
        };
        let how = OpenHow {
            flags: (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | nonblock) as u64,
            mode: 0,
            resolve: 0x08 | 0x04 | 0x02 | 0x01,
        };
        let name = CString::new(path)?;
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                self.file.as_raw_fd(),
                name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error()).context("namespace-move-safe-open-failed");
        }
        let file = unsafe { File::from_raw_fd(fd as i32) };
        let m = file.metadata()?;
        if m.dev() != self.dev || (self.btrfs && m.is_dir() && m.ino() == 256) {
            bail!("namespace-move-nested-filesystem");
        }
        Ok(file)
    }
    fn directory(&self, path: &[u8]) -> Result<File> {
        self.open_at(path, libc::O_RDONLY | libc::O_DIRECTORY)
    }
    fn regular(&self, path: &[u8]) -> Result<File> {
        let file = self.open_at(path, libc::O_RDONLY)?;
        if !file.metadata()?.is_file() {
            bail!("namespace-move-source-changed");
        }
        Ok(file)
    }
    fn parent(&self, path: &[u8]) -> Result<(File, CString)> {
        valid_relative_bytes(path)?;
        if path.is_empty() {
            bail!("namespace-move-root-operation-refused");
        }
        let at = path.iter().rposition(|b| *b == b'/');
        let (parent, name) = at.map_or((&b""[..], path), |at| (&path[..at], &path[at + 1..]));
        Ok((self.directory(parent)?, CString::new(name)?))
    }
    fn names(&self, path: &[u8], max: usize) -> Result<Vec<OsString>> {
        let directory = self.directory(path)?;
        let mut names = Vec::new();
        for item in fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))? {
            if names.len() >= max {
                bail!("namespace-move-entry-budget");
            }
            names.push(item?.file_name());
        }
        names.sort();
        Ok(names)
    }
    fn unlink(&self, path: &[u8], directory: bool) -> Result<()> {
        let (parent, name) = self.parent(path)?;
        let result = unsafe {
            libc::unlinkat(
                parent.as_raw_fd(),
                name.as_ptr(),
                if directory { libc::AT_REMOVEDIR } else { 0 },
            )
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        parent.sync_all()?;
        Ok(())
    }
}

fn valid_relative_bytes(path: &[u8]) -> Result<()> {
    if path.len() > 4096
        || path.first() == Some(&b'/')
        || path.contains(&0)
        || (!path.is_empty()
            && path
                .split(|b| *b == b'/')
                .any(|part| part.is_empty() || part == b"." || part == b".."))
    {
        bail!("namespace-move-relative-path-invalid");
    }
    Ok(())
}
fn child_path(parent: &[u8], name: &std::ffi::OsStr) -> Result<Vec<u8>> {
    let mut path = parent.to_vec();
    if !path.is_empty() {
        path.push(b'/');
    }
    path.extend_from_slice(name.as_bytes());
    valid_relative_bytes(&path)?;
    Ok(path)
}
fn attrs_name_allowed(name: &[u8], directory: bool) -> bool {
    name.starts_with(b"user.")
        || name == b"system.posix_acl_access"
        || (directory && name == b"system.posix_acl_default")
}

fn read_xattrs(file: &File, directory: bool) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let size = unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) };
    if size < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EOPNOTSUPP) {
            return Ok(Vec::new());
        }
        return Err(error.into());
    }
    if size as usize > XATTR_LIMIT {
        bail!("namespace-move-xattr-budget");
    }
    let mut names = vec![0u8; size as usize];
    if size > 0 {
        let read =
            unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
        if read < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        names.truncate(read as usize);
    }
    let mut values = Vec::new();
    let mut budget = names.len();
    for name in names.split(|b| *b == 0).filter(|name| !name.is_empty()) {
        // Losing a security label, fscrypt policy, NFSv4 ACL, capability or
        // unknown storage property silently would change the security model.
        if !attrs_name_allowed(name, directory) {
            bail!("namespace-move-xattr-unsupported");
        }
        if values.len() >= 128 {
            bail!("namespace-move-xattr-budget");
        }
        let key = CString::new(name)?;
        let size =
            unsafe { libc::fgetxattr(file.as_raw_fd(), key.as_ptr(), std::ptr::null_mut(), 0) };
        if size < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        budget = budget
            .checked_add(size as usize)
            .context("namespace-move-xattr-budget")?;
        if budget > XATTR_LIMIT {
            bail!("namespace-move-xattr-budget");
        }
        let mut value = vec![0u8; size as usize];
        if size > 0 {
            let read = unsafe {
                libc::fgetxattr(
                    file.as_raw_fd(),
                    key.as_ptr(),
                    value.as_mut_ptr().cast(),
                    value.len(),
                )
            };
            if read < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            if read != size {
                bail!("namespace-move-source-changed");
            }
        }
        values.push((name.to_vec(), value));
    }
    values.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(values)
}
fn supported_flags(file: &File) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let mut flags: libc::c_long = 0;
        let request = 0x80086601u64;
        let rc = unsafe { libc::ioctl(file.as_raw_fd(), request as _, &mut flags) };
        if rc < 0 {
            let error = std::io::Error::last_os_error();
            if !matches!(
                error.raw_os_error(),
                Some(libc::ENOTTY) | Some(libc::EOPNOTSUPP) | Some(libc::EINVAL)
            ) {
                return Err(error.into());
            }
        } else {
            let internal = 0x0008_0000 | 0x0004_0000 | 0x0000_1000 | 0x1000_0000;
            if (flags as u64) & !internal != 0 {
                bail!("namespace-move-inode-flags-unsupported");
            }
        }
    }
    Ok(())
}
fn attributes(file: &File) -> Result<Attributes> {
    let m = file.metadata()?;
    supported_flags(file)?;
    let xattrs = read_xattrs(file, m.is_dir())?;
    let after = file.metadata()?;
    if Fingerprint::of(&m) != Fingerprint::of(&after) {
        bail!("namespace-move-source-changed");
    }
    Ok(Attributes {
        mode: m.mode() & 0o7777,
        uid: m.uid(),
        gid: m.gid(),
        mtime: m.mtime(),
        mtime_nsec: m.mtime_nsec(),
        xattrs,
    })
}
fn read_link(root: &Root, path: &[u8]) -> Result<Vec<u8>> {
    let (parent, name) = root.parent(path)?;
    let mut bytes = vec![0u8; 4097];
    let len = unsafe {
        libc::readlinkat(
            parent.as_raw_fd(),
            name.as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if len < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if len == 0 || len as usize > 4096 {
        bail!("namespace-move-symlink-invalid");
    }
    bytes.truncate(len as usize);
    Ok(bytes)
}

pub(super) fn scan(
    root: &Root,
    max_entries: usize,
    max_bytes: u64,
    hash_files: bool,
    tick: &mut impl FnMut() -> Result<()>,
) -> Result<Manifest> {
    fn visit(
        root: &Root,
        path: Vec<u8>,
        depth: usize,
        max_entries: usize,
        max_bytes: u64,
        hash_files: bool,
        tick: &mut impl FnMut() -> Result<()>,
        manifest: &mut Manifest,
        budget: &mut usize,
        links: &mut BTreeMap<(u64, u64), (Vec<u8>, u64, u64)>,
    ) -> Result<()> {
        tick()?;
        if manifest.entries.len() >= max_entries || depth > 128 {
            bail!("namespace-move-entry-budget");
        }
        let pin = root.open_at(&path, libc::O_PATH)?;
        let m = pin.metadata()?;
        let fingerprint = Fingerprint::of(&m);
        let mut kind = Kind::Directory;
        let mut link = None;
        let mut digest = None;
        let attributes = if m.is_symlink() {
            if m.nlink() != 1 {
                bail!("namespace-move-symlink-hardlink-unsupported");
            }
            kind = Kind::Symlink;
            link = Some(read_link(root, &path)?);
            // Linux user xattrs cannot be set on symlinks. Other symlink
            // labels need a dedicated policy-preserving adapter.
            let (parent, name) = root.parent(&path)?;
            let derived = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()))
                .join(OsString::from_vec(name.as_bytes().to_vec()));
            let c = CString::new(derived.as_os_str().as_bytes())?;
            let attrs = unsafe { libc::llistxattr(c.as_ptr(), std::ptr::null_mut(), 0) };
            if attrs > 0 {
                bail!("namespace-move-symlink-xattr-unsupported");
            }
            if attrs < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EOPNOTSUPP)
            {
                return Err(std::io::Error::last_os_error().into());
            }
            Attributes {
                mode: m.mode() & 0o7777,
                uid: m.uid(),
                gid: m.gid(),
                mtime: m.mtime(),
                mtime_nsec: m.mtime_nsec(),
                xattrs: Vec::new(),
            }
        } else if m.is_file() {
            kind = Kind::File;
            manifest.files = manifest
                .files
                .checked_add(1)
                .context("namespace-move-size-overflow")?;
            manifest.bytes = manifest
                .bytes
                .checked_add(m.len())
                .context("namespace-move-size-overflow")?;
            if manifest.bytes > max_bytes {
                bail!("namespace-move-byte-budget");
            }
            if m.nlink() > 1 {
                let row = links
                    .entry((m.dev(), m.ino()))
                    .or_insert_with(|| (path.clone(), m.nlink(), 0));
                row.2 += 1;
                if row.0 != path {
                    kind = Kind::Hardlink;
                    link = Some(row.0.clone());
                }
            }
            let mut file = root.regular(&path)?;
            if Fingerprint::of(&file.metadata()?) != fingerprint {
                bail!("namespace-move-source-changed");
            }
            let attrs = attributes(&file)?;
            if hash_files {
                digest = Some(hash_file(&mut file, m.len(), tick)?);
            }
            if Fingerprint::of(&file.metadata()?) != fingerprint {
                bail!("namespace-move-source-changed");
            }
            attrs
        } else if m.is_dir() {
            attributes(&root.directory(&path)?)?
        } else {
            let _ = m.file_type().is_fifo();
            bail!("namespace-move-special-file-unsupported");
        };
        let entry = Entry {
            path: path.clone(),
            kind,
            attributes,
            fingerprint: fingerprint.clone(),
            link,
            sha256: digest,
        };
        *budget = budget
            .checked_add(serde_json::to_vec(&entry)?.len())
            .context("namespace-move-manifest-budget")?;
        if *budget > MANIFEST_LIMIT {
            bail!("namespace-move-manifest-budget");
        }
        manifest.entries.push(entry);
        if m.is_dir() {
            for name in root.names(
                &path,
                max_entries.saturating_sub(manifest.entries.len()).max(1),
            )? {
                visit(
                    root,
                    child_path(&path, &name)?,
                    depth + 1,
                    max_entries,
                    max_bytes,
                    hash_files,
                    tick,
                    manifest,
                    budget,
                    links,
                )?;
            }
        }
        let after = root.open_at(&path, libc::O_PATH)?.metadata()?;
        if Fingerprint::of(&after) != fingerprint {
            bail!("namespace-move-source-changed");
        }
        Ok(())
    }
    let mut manifest = Manifest {
        entries: Vec::new(),
        files: 0,
        bytes: 0,
    };
    let mut links = BTreeMap::new();
    visit(
        root,
        Vec::new(),
        0,
        max_entries,
        max_bytes,
        hash_files,
        tick,
        &mut manifest,
        &mut 0,
        &mut links,
    )?;
    if links.values().any(|(_, expected, seen)| expected != seen) {
        bail!("namespace-move-external-hardlink");
    }
    Ok(manifest)
}

fn hash_file(
    file: &mut File,
    expected: u64,
    tick: &mut impl FnMut() -> Result<()>,
) -> Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; COPY_CHUNK];
    let mut total = 0u64;
    while total < expected {
        tick()?;
        let wanted = ((expected - total).min(COPY_CHUNK as u64)) as usize;
        file.read_exact(&mut buffer[..wanted])?;
        hash.update(&buffer[..wanted]);
        total += wanted as u64;
    }
    let mut extra = [0u8; 1];
    if file.read(&mut extra)? != 0 {
        bail!("namespace-move-source-changed");
    }
    Ok(hex::encode(hash.finalize()))
}
fn apply_attributes(file: &File, attributes: &Attributes) -> Result<()> {
    if attributes.mode > 0o7777 || !(0..1_000_000_000).contains(&attributes.mtime_nsec) {
        bail!("namespace-move-metadata-invalid");
    }
    if unsafe { libc::fchown(file.as_raw_fd(), attributes.uid, attributes.gid) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if unsafe { libc::fchmod(file.as_raw_fd(), attributes.mode) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let directory = file.metadata()?.is_dir();
    let current = read_xattrs(file, directory)?;
    for (name, _) in current {
        if !attributes.xattrs.iter().any(|(key, _)| key == &name) {
            let name = CString::new(name)?;
            if unsafe { libc::fremovexattr(file.as_raw_fd(), name.as_ptr()) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
    }
    let mut total = 0usize;
    let mut seen = BTreeSet::new();
    for (name, value) in &attributes.xattrs {
        total = total
            .checked_add(name.len() + value.len())
            .context("namespace-move-xattr-budget")?;
        if total > XATTR_LIMIT || !attrs_name_allowed(name, directory) || !seen.insert(name) {
            bail!("namespace-move-xattr-unsupported");
        }
        let name = CString::new(name.as_slice())?;
        if unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT as _,
        },
        libc::timespec {
            tv_sec: attributes.mtime as _,
            tv_nsec: attributes.mtime_nsec as _,
        },
    ];
    if unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    file.sync_all()?;
    if self::attributes(file)? != *attributes {
        bail!("namespace-move-metadata-postcondition-failed");
    }
    Ok(())
}
fn apply_symlink_attributes(root: &Root, entry: &Entry) -> Result<()> {
    let (parent, name) = root.parent(&entry.path)?;
    let attrs = &entry.attributes;
    if unsafe {
        libc::fchownat(
            parent.as_raw_fd(),
            name.as_ptr(),
            attrs.uid,
            attrs.gid,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT as _,
        },
        libc::timespec {
            tv_sec: attrs.mtime as _,
            tv_nsec: attrs.mtime_nsec as _,
        },
    ];
    if unsafe {
        libc::utimensat(
            parent.as_raw_fd(),
            name.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    parent.sync_all()?;
    Ok(())
}

/// Only the target root, pinned beneath its protected private container, may
/// lose stale copy entries. No recursive/path-following removal is used.
fn prune_target(
    target: &Root,
    desired: &Manifest,
    max_entries: usize,
    max_bytes: u64,
    tick: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    // A crash may leave one old file plus its private replacement. Bound this
    // recovery inventory separately; the desired tree still has the original
    // policy budget. The metadata/manifest memory limit remains unchanged.
    let old = scan(
        target,
        max_entries.saturating_mul(2).saturating_add(32),
        max_bytes.saturating_mul(2),
        false,
        tick,
    )?;
    let map = desired
        .entries
        .iter()
        .map(|entry| (&entry.path, &entry.kind))
        .collect::<BTreeMap<_, _>>();
    for entry in old.entries.iter().rev() {
        if entry.path.is_empty() {
            continue;
        }
        let keep = map
            .get(&entry.path)
            .is_some_and(|kind| **kind == entry.kind || (kind.regular() && entry.kind.regular()));
        if !keep {
            tick()?;
            target.unlink(&entry.path, entry.kind == Kind::Directory)?;
        }
    }
    Ok(())
}
pub(super) fn copy_tree(
    source: &Root,
    target: &Root,
    mut manifest: Manifest,
    max_entries: usize,
    max_bytes: u64,
    tick: &mut impl FnMut() -> Result<()>,
    checkpoint: &mut impl FnMut(&Entry) -> Result<Option<String>>,
) -> Result<Manifest> {
    prune_target(target, &manifest, max_entries, max_bytes, tick)?;
    for entry in &mut manifest.entries {
        tick()?;
        if Fingerprint::of(&source.open_at(&entry.path, libc::O_PATH)?.metadata()?)
            != entry.fingerprint
        {
            bail!("namespace-move-source-changed");
        }
        match entry.kind {
            Kind::Directory => {
                if !entry.path.is_empty() {
                    let (parent, name) = target.parent(&entry.path)?;
                    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0
                        && std::io::Error::last_os_error().kind()
                            != std::io::ErrorKind::AlreadyExists
                    {
                        return Err(std::io::Error::last_os_error().into());
                    }
                    let _ = target.directory(&entry.path)?;
                }
            }
            Kind::File => {
                let prior = checkpoint(entry)?;
                if let (Some(hash), Ok(mut existing)) = (prior, target.regular(&entry.path)) {
                    if entry
                        .sha256
                        .as_ref()
                        .is_none_or(|expected| expected == &hash)
                        && existing.metadata()?.len() == entry.fingerprint.len
                        && hash_file(&mut existing, entry.fingerprint.len, tick)? == hash
                    {
                        apply_attributes(&existing, &entry.attributes)?;
                        entry.sha256 = Some(hash);
                        checkpoint(entry)?;
                        continue;
                    }
                }
                let (parent, name) = target.parent(&entry.path)?;
                let temp = CString::new(format!(".shnas-move-stage-{}", uuid::Uuid::new_v4()))?;
                let fd = unsafe {
                    libc::openat(
                        parent.as_raw_fd(),
                        temp.as_ptr(),
                        libc::O_RDWR
                            | libc::O_CREAT
                            | libc::O_EXCL
                            | libc::O_CLOEXEC
                            | libc::O_NOFOLLOW,
                        0o600,
                    )
                };
                if fd < 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                let mut output = unsafe { File::from_raw_fd(fd) };
                let result = (|| -> Result<String> {
                    let mut input = source.regular(&entry.path)?;
                    if Fingerprint::of(&input.metadata()?) != entry.fingerprint {
                        bail!("namespace-move-source-changed");
                    }
                    let mut buffer = vec![0u8; COPY_CHUNK];
                    let mut hash = Sha256::new();
                    let mut copied = 0;
                    while copied < entry.fingerprint.len {
                        tick()?;
                        let wanted =
                            ((entry.fingerprint.len - copied).min(COPY_CHUNK as u64)) as usize;
                        input.read_exact(&mut buffer[..wanted])?;
                        hash.update(&buffer[..wanted]);
                        if buffer[..wanted].iter().all(|byte| *byte == 0) {
                            output.seek(SeekFrom::Current(wanted as i64))?;
                        } else {
                            output.write_all(&buffer[..wanted])?;
                        }
                        copied += wanted as u64;
                    }
                    output.set_len(entry.fingerprint.len)?;
                    let mut extra = [0u8; 1];
                    if input.read(&mut extra)? != 0
                        || Fingerprint::of(&input.metadata()?) != entry.fingerprint
                        || attributes(&input)? != entry.attributes
                    {
                        bail!("namespace-move-source-changed");
                    }
                    apply_attributes(&output, &entry.attributes)?;
                    output.sync_all()?;
                    let digest = hex::encode(hash.finalize());
                    if let Some(expected) = &entry.sha256 {
                        if *expected != digest {
                            bail!("namespace-move-source-changed");
                        }
                    }
                    // The previous target is a private staged copy. A rename
                    // replaces that one directory entry without following it.
                    if unsafe {
                        libc::renameat(
                            parent.as_raw_fd(),
                            temp.as_ptr(),
                            parent.as_raw_fd(),
                            name.as_ptr(),
                        )
                    } != 0
                    {
                        return Err(std::io::Error::last_os_error().into());
                    }
                    parent.sync_all()?;
                    Ok(digest)
                })();
                if result.is_err() {
                    let _ = unsafe { libc::unlinkat(parent.as_raw_fd(), temp.as_ptr(), 0) };
                }
                entry.sha256 = Some(result?);
                checkpoint(entry)?;
            }
            Kind::Hardlink => {
                let primary = entry
                    .link
                    .as_deref()
                    .context("namespace-move-hardlink-invalid")?;
                let (primary_parent, primary_name) = target.parent(primary)?;
                let (parent, name) = target.parent(&entry.path)?;
                if target.open_at(&entry.path, libc::O_PATH).is_ok() {
                    target.unlink(&entry.path, false)?;
                }
                if unsafe {
                    libc::linkat(
                        primary_parent.as_raw_fd(),
                        primary_name.as_ptr(),
                        parent.as_raw_fd(),
                        name.as_ptr(),
                        0,
                    )
                } != 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
                parent.sync_all()?;
                let mut file = target.regular(&entry.path)?;
                entry.sha256 = Some(hash_file(&mut file, entry.fingerprint.len, tick)?);
                checkpoint(entry)?;
            }
            Kind::Symlink => {
                if target.open_at(&entry.path, libc::O_PATH).is_ok() {
                    target.unlink(&entry.path, false)?;
                }
                let (parent, name) = target.parent(&entry.path)?;
                let link = CString::new(
                    entry
                        .link
                        .as_deref()
                        .context("namespace-move-symlink-invalid")?,
                )?;
                if unsafe { libc::symlinkat(link.as_ptr(), parent.as_raw_fd(), name.as_ptr()) } != 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
                apply_symlink_attributes(target, entry)?;
                checkpoint(entry)?;
            }
        }
    }
    // Creating descendants changes parent timestamps and inherited ACLs. Apply
    // directory metadata last, while the entire target container is private.
    for entry in manifest
        .entries
        .iter()
        .rev()
        .filter(|entry| entry.kind == Kind::Directory)
    {
        tick()?;
        apply_attributes(&target.directory(&entry.path)?, &entry.attributes)?;
        checkpoint(entry)?;
    }
    source.sync()?;
    target.sync()?;
    Ok(manifest)
}

pub(super) fn verify_trees(
    source: &Root,
    target: &Root,
    max_entries: usize,
    max_bytes: u64,
    tick: &mut impl FnMut() -> Result<()>,
) -> Result<Manifest> {
    let before = scan(source, max_entries, max_bytes, true, tick)?;
    let copied = scan(target, max_entries, max_bytes, true, tick)?;
    if before.digest()? != copied.digest()? {
        bail!("namespace-move-copy-verification-failed");
    }
    let after = scan(source, max_entries, max_bytes, false, tick)?;
    if before.entries.len() != after.entries.len()
        || before.entries.iter().zip(&after.entries).any(|(a, b)| {
            a.path != b.path
                || a.fingerprint != b.fingerprint
                || a.attributes != b.attributes
                || a.kind != b.kind
                || a.link != b.link
        })
    {
        bail!("namespace-move-source-changed");
    }
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn roots() -> (tempfile::TempDir, Root, Root, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let target = temp.path().join("target");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        let a = Root::open(&source, BackendKind::Other).unwrap();
        let b = Root::open(&target, BackendKind::Other).unwrap();
        (temp, a, b, source, target)
    }
    #[test]
    fn copies_unicode_raw_names_sparse_data_modes_xattrs_hardlinks_and_symlinks() {
        let (_tmp, source, target, a, b) = roots();
        fs::create_dir(a.join("하위 폴더")).unwrap();
        let file = a.join("하위 폴더/data");
        fs::write(&file, vec![0u8; 3 * COPY_CHUNK + 19]).unwrap();
        let mut opened = OpenOptions::new().write(true).open(&file).unwrap();
        opened.seek(SeekFrom::Start(COPY_CHUNK as u64 + 3)).unwrap();
        opened.write_all(b"payload").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let name = CString::new("user.test").unwrap();
        assert_eq!(
            unsafe {
                libc::fsetxattr(
                    opened.as_raw_fd(),
                    name.as_ptr(),
                    b"attribute".as_ptr().cast(),
                    9,
                    0,
                )
            },
            0
        );
        fs::hard_link(&file, a.join("other-name")).unwrap();
        std::os::unix::fs::symlink("/must/not/be/read", a.join("outside-link")).unwrap();
        fs::write(a.join(OsString::from_vec(vec![0xff, b'x'])), b"raw-name").unwrap();
        let plan = scan(&source, 100, 32 * 1024 * 1024, false, &mut || Ok(())).unwrap();
        let copied = copy_tree(
            &source,
            &target,
            plan,
            100,
            32 * 1024 * 1024,
            &mut || Ok(()),
            &mut |_| Ok(None),
        )
        .unwrap();
        assert_eq!(copied.files, 3);
        let proof = verify_trees(&source, &target, 100, 32 * 1024 * 1024, &mut || Ok(())).unwrap();
        assert_eq!(proof.files, 3);
        assert_eq!(
            fs::read_link(b.join("outside-link")).unwrap(),
            Path::new("/must/not/be/read")
        );
        assert_eq!(
            fs::metadata(b.join("other-name")).unwrap().ino(),
            fs::metadata(b.join("하위 폴더/data")).unwrap().ino()
        );
        assert!(fs::metadata(b.join("other-name")).unwrap().blocks() * 512 < 3 * COPY_CHUNK as u64);
        assert_eq!(
            fs::metadata(b.join("other-name")).unwrap().mode() & 0o7777,
            0o640
        );
    }
    #[test]
    fn rejects_external_hardlinks_special_files_and_parent_symlink_retarget() {
        let (tmp, source, _target, a, _b) = roots();
        fs::write(tmp.path().join("outside"), b"private").unwrap();
        fs::hard_link(tmp.path().join("outside"), a.join("leak")).unwrap();
        assert_eq!(
            scan(&source, 100, 100, false, &mut || Ok(()))
                .unwrap_err()
                .to_string(),
            "namespace-move-external-hardlink"
        );
        fs::remove_file(a.join("leak")).unwrap();
        let fifo = CString::new(a.join("fifo").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(
            scan(&source, 100, 100, false, &mut || Ok(()))
                .unwrap_err()
                .to_string(),
            "namespace-move-special-file-unsupported"
        );
        fs::remove_file(a.join("fifo")).unwrap();
        std::os::unix::fs::symlink(tmp.path(), a.join("alias")).unwrap();
        assert!(source.regular(b"alias/outside").is_err());
    }
    #[test]
    fn interruption_and_same_length_corruption_cannot_pass_final_verification() {
        let (_tmp, source, target, a, b) = roots();
        fs::write(a.join("file"), vec![0x5a; 2 * COPY_CHUNK]).unwrap();
        let plan = scan(&source, 100, 8 * COPY_CHUNK as u64, false, &mut || Ok(())).unwrap();
        // Interrupt because bytes reached the private staging file, not
        // because the implementation happened to call tick N times.
        let mut interrupted = false;
        let error = copy_tree(
            &source,
            &target,
            plan,
            100,
            8 * COPY_CHUNK as u64,
            &mut || {
                if fs::read_dir(&b)?.any(|entry| {
                    entry
                        .ok()
                        .and_then(|entry| entry.metadata().ok())
                        .is_some_and(|meta| meta.is_file() && meta.len() >= COPY_CHUNK as u64)
                }) {
                    interrupted = true;
                    bail!("fixture-interrupt");
                }
                Ok(())
            },
            &mut |_| Ok(None),
        )
        .unwrap_err();
        assert!(interrupted);
        assert_eq!(error.to_string(), "fixture-interrupt");
        assert_eq!(
            fs::read(a.join("file")).unwrap(),
            vec![0x5a; 2 * COPY_CHUNK]
        );
        assert_eq!(fs::read_dir(&b).unwrap().count(), 0);
        let plan = scan(&source, 100, 8 * COPY_CHUNK as u64, false, &mut || Ok(())).unwrap();
        copy_tree(
            &source,
            &target,
            plan,
            100,
            8 * COPY_CHUNK as u64,
            &mut || Ok(()),
            &mut |_| Ok(None),
        )
        .unwrap();
        fs::write(b.join("file"), vec![0x42; 2 * COPY_CHUNK]).unwrap();
        assert_eq!(
            verify_trees(&source, &target, 100, 8 * COPY_CHUNK as u64, &mut || Ok(()))
                .unwrap_err()
                .to_string(),
            "namespace-move-copy-verification-failed"
        );
    }
    #[test]
    fn source_changed_after_dry_run_is_retained_and_not_accepted_as_verified() {
        let (_tmp, source, target, a, b) = roots();
        fs::write(a.join("file"), b"before").unwrap();
        let plan = scan(&source, 100, 100, false, &mut || Ok(())).unwrap();
        fs::write(a.join("file"), b"after!").unwrap();
        assert!(copy_tree(
            &source,
            &target,
            plan,
            100,
            100,
            &mut || Ok(()),
            &mut |_| Ok(None)
        )
        .is_err());
        assert_eq!(fs::read(a.join("file")).unwrap(), b"after!");
        assert!(!b.join("file").exists());
    }
}

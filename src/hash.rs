//! Dependency-free content hashing for drift / upgrade detection.
//!
//! Uses FNV-1a (64-bit) over file contents, plus the relative path of each
//! file so renames register as changes. This is not cryptographic; it only
//! needs to be stable and collision-resistant enough to tell "changed" from
//! "unchanged".

use std::path::Path;

use crate::error::{MindError, Result};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Copy)]
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(FNV_OFFSET)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }
    fn finish_hex(self) -> String {
        format!("{:016x}", self.0)
    }
    /// The raw digest, for folding one hash into another as a field.
    fn value(self) -> u64 {
        self.0
    }
}

/// Hash an arbitrary string, returning its 16-hex-digit FNV-1a digest.
///
/// Used where a value needs to be folded down to a short, fixed-length,
/// filesystem-safe token rather than embedded verbatim -- e.g. the
/// clone-dir leaf falls back to this when the readable, percent-encoded
/// `item_path` segment would push the leaf past a safe length (STO-70).
/// Not cryptographic (see the module doc); only needs to be stable and
/// collision-resistant enough for that purpose.
pub(crate) fn hash_str(s: &str) -> String {
    let mut h = Fnv::new();
    h.write(s.as_bytes());
    h.finish_hex()
}

/// Fingerprint a file's bytes as `<length>:<FNV-1a digest>`: enough to tell
/// whether a file still holds what it did (LIFE-64), not cryptographic.
pub(crate) fn fingerprint_bytes(bytes: &[u8]) -> String {
    let mut h = Fnv::new();
    h.write(bytes);
    format!("{}:{}", bytes.len(), h.finish_hex())
}

/// Hash an item path: a single file, or a directory hashed recursively, with
/// NO ignore rules applied -- not even the IGN-2 built-ins (`.git`, `.hg`,
/// `.svn`, `.bzr`): it calls [`hash_path_ignoring`] with
/// `IgnoreSet::default()`, which is an empty rule set and is NOT the same as
/// [`crate::ignore::IgnoreSet::builtin()`].
///
/// NEVER compare this result against a recorded manifest hash: the manifest
/// hash was computed with the item's own effective ignore set (its declared
/// patterns plus the IGN-2 built-ins), so a directory containing anything
/// those rules would exclude -- most commonly `.git/`, which every
/// `path = "."` item has -- hashes differently here forever, and the
/// comparison reports permanent, unfixable drift (H1). Prefer
/// [`crate::discovery::catalog::CatalogItem::content_hash`], which cannot be called
/// without the item's own ignore set, for any comparison against a manifest
/// hash. This is `pub(crate)`, not `pub`: the one remaining caller
/// (`review.rs`) hashes single files it already knows carry no ignorable
/// content, never a value compared against a recorded hash.
///
/// Symlinks are never followed (LIFE-34): a symlink entry is hashed by its
/// relative path and link-target string, so retargeting is detected and a
/// symlink cycle cannot cause unbounded recursion.
///
/// Framing (LIFE-35): every field is length-prefixed (8-byte LE u64) and each
/// entry carries a 1-byte type tag (`b'F'` for file, `b'S'` for symlink).
/// This prevents distinct `(path, content)` pairs from colliding due to
/// ambiguous byte boundaries, and prevents a regular file whose name begins
/// with "symlink:" from producing the same hash as a symlink of that stem.
pub(crate) fn hash_path(path: &Path) -> Result<String> {
    hash_path_ignoring(path, &crate::ignore::IgnoreSet::default())
}

/// [`hash_path`], excluding what `ignore` matches (IGN-10).
///
/// This is the hash an ITEM is measured by, and it must agree exactly with what
/// the install copy wrote: a file hashed but not installed makes `upgrade`
/// offer a change the user cannot see in the installed item, and a file
/// installed but not hashed makes a change to it invisible to drift detection.
/// Prefer `CatalogItem::content_hash`, which cannot be called without the
/// item's own set.
pub fn hash_path_ignoring(path: &Path, ignore: &crate::ignore::IgnoreSet) -> Result<String> {
    let mut h = Fnv::new();
    let meta = std::fs::symlink_metadata(path).map_err(|e| MindError::io(path, e))?;
    if meta.file_type().is_symlink() {
        // Type tag + length-prefixed target so the symlink hash is always
        // distinct from a regular file whose raw bytes happen to match.
        // spec: LIFE-35
        let target = std::fs::read_link(path).map_err(|e| MindError::io(path, e))?;
        let target_bytes = os_bytes(target.as_os_str());
        h.write(b"S");
        h.write(&(target_bytes.len() as u64).to_le_bytes());
        h.write(&target_bytes);
    } else if meta.is_dir() {
        let mut files = Vec::new();
        collect_files(path, path, &mut files, ignore)?;
        files.sort_by(entry_order);
        // spec: LIFE-35 - length-prefixed fields prevent (path, content) split
        // collisions across entries.
        let mut buf = vec![0u8; READ_BUF];
        for (tag, rel, content) in files {
            h.write(&[tag]);
            h.write(&(rel.len() as u64).to_le_bytes());
            h.write(&rel);
            match content {
                Content::Link(bytes) => {
                    h.write(&(bytes.len() as u64).to_le_bytes());
                    h.write(&bytes);
                }
                Content::File(file) => write_framed_file(&mut h, &file, &mut buf)?,
            }
        }
    } else {
        // Plain file: type tag + raw content. No length-prefix on content needed
        // for single-file hashes since there is only one field; the type tag
        // still distinguishes the file hash from any symlink hash.
        // spec: LIFE-35 LIFE-65
        if !meta.is_file() {
            return Err(crate::install::not_regular_file(path));
        }
        let mut file = crate::install::open_regular(path)?;
        h.write(&[file_tag(&meta)]);
        stream_into(&mut h, &mut file, path, &mut vec![0u8; READ_BUF])?;
    }
    Ok(h.finish_hex())
}

/// Test-only convenience: [`stat_fingerprint_ignoring`] with an empty
/// (`IgnoreSet::default()`) rule set. See that function's doc for the full
/// rationale; the shipping code always calls the ignoring form so it sees the
/// same tree the recorded hash does (IGN-10).
#[cfg(test)]
pub(crate) fn stat_fingerprint(path: &Path) -> Result<String> {
    stat_fingerprint_ignoring(path, &crate::ignore::IgnoreSet::default())
}

/// A cheap change-detection fingerprint for the same tree [`hash_path_ignoring`]
/// hashes: the identical walk, but reading each entry's stat fields -- `mtime`,
/// `size`, and, under `cfg(unix)`, `ctime` and inode number -- instead of its
/// contents. Symlinks are still not followed and still contribute their target
/// string (which is cheap and catches a retarget).
///
/// This is NOT a content hash and must never be compared against a recorded
/// manifest hash. Its only use is to decide whether re-reading content is
/// warranted: equal fingerprint means "nothing observably changed, reuse the
/// previous content hash". The real blind spot is not filesystem mtime
/// granularity: it is any mtime-PRESERVING replacement at unchanged size --
/// `cp -p`, `rsync -a`, `tar -p`, `touch -r`, some FUSE/network mounts -- which
/// leaves `(mtime, size)` alone regardless of granularity. Folding in `ctime`
/// and the inode number under `cfg(unix)` closes this for the realistic cases:
/// `ctime` cannot be set from userland and changes on every write (even one
/// that deliberately preserves `mtime`), and those tools' usual "preserve
/// mtime" replace (write a new file, then rename it over the old path) swaps
/// the inode too. This is why the only caller is the TUI's display-side
/// staleness memo (tui/data.rs, TUI-72); every path that ACTS on a hash
/// (`upgrade`, `introspect`, `recall`) calls `CatalogItem::content_hash`
/// (which calls `hash_path_ignoring` with the item's own ignore set) and is
/// unaffected by any residual gap here.
///
/// The fingerprint gates whether the TUI re-hashes (TUI-72), so it has to see
/// the same tree the hash does: a fingerprint that noticed an ignored file
/// would drive a re-hash that always returns the same value, and one that
/// missed a real change would suppress a re-hash that mattered.
pub(crate) fn stat_fingerprint_ignoring(
    path: &Path,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<String> {
    let mut h = Fnv::new();
    let meta = std::fs::symlink_metadata(path).map_err(|e| MindError::io(path, e))?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(path).map_err(|e| MindError::io(path, e))?;
        let target_bytes = os_bytes(target.as_os_str());
        h.write(b"S");
        h.write(&(target_bytes.len() as u64).to_le_bytes());
        h.write(&target_bytes);
    } else if meta.is_dir() {
        let mut entries = Vec::new();
        collect_stats(path, path, &mut entries, 0, ignore)?;
        entries.sort();
        for (tag, rel, mtime, size, ino, ctime) in entries {
            h.write(&[tag]);
            h.write(&(rel.len() as u64).to_le_bytes());
            h.write(&rel);
            h.write(&mtime.to_le_bytes());
            h.write(&size.to_le_bytes());
            h.write(&ino.to_le_bytes());
            h.write(&ctime.to_le_bytes());
        }
    } else {
        let (ino, ctime) = unix_stat_fields(&meta);
        h.write(b"F");
        h.write(&mtime_nanos(&meta, path)?.to_le_bytes());
        h.write(&meta.len().to_le_bytes());
        h.write(&ino.to_le_bytes());
        h.write(&ctime.to_le_bytes());
    }
    Ok(h.finish_hex())
}

/// `(inode, ctime_nanos)` for a stat entry, under `cfg(unix)`
/// (`std::os::unix::fs::MetadataExt`). `ctime` cannot be set from userland --
/// it is bumped by the kernel on any inode metadata change, including a write
/// that deliberately preserves `mtime` -- so it closes `stat_fingerprint`'s
/// realistic blind spot (see its doc). Always `(0, 0)` on a non-unix target, so
/// the fingerprint still compiles and functions there, just without this extra
/// coverage.
#[cfg(unix)]
fn unix_stat_fields(meta: &std::fs::Metadata) -> (u64, i128) {
    use std::os::unix::fs::MetadataExt;
    let ctime_nanos = meta.ctime() as i128 * 1_000_000_000 + meta.ctime_nsec() as i128;
    (meta.ino(), ctime_nanos)
}

#[cfg(not(unix))]
fn unix_stat_fields(_meta: &std::fs::Metadata) -> (u64, i128) {
    (0, 0)
}

/// Modification time as signed nanoseconds since the epoch. Signed (not the
/// previous `u128` with `unwrap_or(0)`) so a pre-epoch mtime keeps its own
/// distinct value instead of every pre-epoch timestamp collapsing to the same
/// constant, which would make two edits between two pre-epoch mtimes invisible
/// to the fingerprint. An error (a platform or filesystem that does not report
/// mtime) propagates tagged with the real file path -- not a placeholder -- so
/// the caller falls back to a real content hash rather than trusting a
/// constant fingerprint.
fn mtime_nanos(meta: &std::fs::Metadata, path: &Path) -> Result<i128> {
    let t = meta.modified().map_err(|e| MindError::io(path, e))?;
    Ok(match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    })
}

/// One fingerprinted entry: `(type_tag, relative_path_bytes, mtime_nanos, size,
/// inode, ctime_nanos)`.
type StatEntry = (u8, Vec<u8>, i128, u64, u64, i128);

/// Walk `dir` and collect one [`StatEntry`] per symlink and regular file: the
/// [`collect_files`] walk with `stat` in place of `read`. For a symlink entry
/// the `size`/`ctime` slots double as a folded
/// target-string digest / zero (safe because the type tag is hashed first, so
/// a symlink entry can never be mistaken for a file entry regardless of what
/// numbers land in those slots). Depth-capped like [`collect_files_at`]
/// (LIFE-52), so a pathological tree is an error here too, not a stack overflow.
fn collect_stats(
    root: &Path,
    dir: &Path,
    out: &mut Vec<StatEntry>,
    depth: usize,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<()> {
    if depth > crate::install::MAX_ITEM_TREE_DEPTH {
        return Err(crate::install::depth_exceeded(dir));
    }
    let rd = std::fs::read_dir(dir).map_err(|e| MindError::io(dir, e))?;
    for entry in rd {
        let entry = entry.map_err(|e| MindError::io(dir, e))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| MindError::io(&path, e))?;
        let ft = meta.file_type();
        let rel_path = path.strip_prefix(root).unwrap_or(&path);
        // spec: IGN-10 -- the fingerprint sees exactly the tree the hash does.
        if ignore.is_ignored(rel_path, ft.is_dir()) {
            continue;
        }
        let rel = os_bytes(rel_path.as_os_str()).into_owned();
        if ft.is_symlink() {
            // Hash the target string, not a stat: a retarget changes it even when
            // the link's own mtime does not.
            let target = std::fs::read_link(&path).map_err(|e| MindError::io(&path, e))?;
            let mut th = Fnv::new();
            th.write(&os_bytes(target.as_os_str()));
            out.push((b'S', rel, 0, th.value(), 0, 0));
        } else if ft.is_dir() {
            collect_stats(root, &path, out, depth + 1, ignore)?;
        } else {
            let (ino, ctime) = unix_stat_fields(&meta);
            out.push((
                b'F',
                rel,
                mtime_nanos(&meta, &path)?,
                meta.len(),
                ino,
                ctime,
            ));
        }
    }
    Ok(())
}

/// What one hashed entry contributes as its content field.
enum Content {
    /// A symlink's target string, which is small and read during the walk.
    Link(Vec<u8>),
    /// A regular file, streamed from this path when it is hashed.
    File(std::path::PathBuf),
}

/// One hashed entry: `(type_tag, relative_path_bytes, content)`.
type Entry = (u8, Vec<u8>, Content);

/// The bytes a path or symlink target contributes to a hash (LIFE-35): the raw
/// OS bytes on unix, so two names differing only in invalid UTF-8 (`a\xff`,
/// `a\xfe`) stay distinct. Off unix, the lossy UTF-8 form. For a valid UTF-8
/// name both are the UTF-8 bytes, the value hashed before this existed.
fn os_bytes(s: &std::ffi::OsStr) -> std::borrow::Cow<'_, [u8]> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::borrow::Cow::Borrowed(s.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::borrow::Cow::Owned(s.to_string_lossy().into_owned().into_bytes())
    }
}

/// The order entries are hashed in: by type tag (`F` files, then `S` symlinks,
/// then `X` executable files), then relative path bytes. For valid UTF-8
/// paths, byte order is `String` order, so hash values match those recorded
/// when the path was a lossy `String`. On unix two entries never share a path,
/// so the order is total and never depends on `read_dir` order.
fn entry_order(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    (a.0, &a.1).cmp(&(b.0, &b.1))
}

/// The read buffer for streaming a file into the hash.
const READ_BUF: usize = 64 * 1024;

/// Stream `reader` into `h` through `buf`, returning the number of bytes read.
fn stream_into(
    h: &mut Fnv,
    reader: &mut impl std::io::Read,
    path: &Path,
    buf: &mut [u8],
) -> Result<u64> {
    let mut total = 0u64;
    loop {
        match reader.read(buf) {
            Ok(0) => return Ok(total),
            Ok(n) => {
                h.write(&buf[..n]);
                total += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(MindError::io(path, e)),
        }
    }
}

/// Write a file's length-prefixed content field (LIFE-35) into `h`, streaming
/// the content rather than holding it.
///
/// The length goes into the hash before the content, so it is taken from the
/// open file's metadata up front and checked against the bytes actually read.
/// A mismatch means the file changed during the read: the hash is rolled back
/// and the file read once more, and a second mismatch is an error naming the
/// file, never a hash of a half-old, half-new file.
fn write_framed_file(h: &mut Fnv, path: &Path, buf: &mut [u8]) -> Result<()> {
    write_framed_with(h, path, buf, || {
        let file = crate::install::open_regular(path)?;
        let len = file.metadata().map_err(|e| MindError::io(path, e))?.len();
        Ok((len, file))
    })
}

/// [`write_framed_file`] over any opener yielding `(stated length, reader)`,
/// so the changed-during-read path can be driven without a real race. The read
/// stops one byte past the stated length: that is enough to see the file grew,
/// without reading the rest of a file that keeps growing.
fn write_framed_with<R: std::io::Read>(
    h: &mut Fnv,
    path: &Path,
    buf: &mut [u8],
    mut open: impl FnMut() -> Result<(u64, R)>,
) -> Result<()> {
    for _ in 0..2 {
        let mut attempt = *h;
        let (len, reader) = open()?;
        attempt.write(&len.to_le_bytes());
        let mut reader = std::io::Read::take(reader, len.saturating_add(1));
        if stream_into(&mut attempt, &mut reader, path, buf)? == len {
            *h = attempt;
            return Ok(());
        }
    }
    Err(MindError::io(
        path,
        std::io::Error::other("the file changed while it was being hashed"),
    ))
}

/// Walk `dir` and collect one [`Entry`] per symlink and regular file.
///
/// Uses `symlink_metadata` at every step so symlinks are never followed
/// (LIFE-34). A symlink entry carries type tag `b'S'` and contributes its
/// link-target string as its content; a regular file carries `b'F'`. The
/// separate type tag prevents a file named `"symlink:foo"` from producing the
/// same triple as a symlink named `"foo"` (LIFE-35). A file's content is not
/// read here: the caller streams it after sorting, so a walk holds paths, not
/// file contents.
fn collect_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<Entry>,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<()> {
    collect_files_at(root, dir, out, 0, ignore)
}

// spec: LIFE-52 -- depth-capped like install.rs's walks; the not-followed
// symlinks (LIFE-34) already prevent cycle recursion, the cap covers plain
// deep nesting.
fn collect_files_at(
    root: &Path,
    dir: &Path,
    out: &mut Vec<Entry>,
    depth: usize,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<()> {
    if depth > crate::install::MAX_ITEM_TREE_DEPTH {
        return Err(crate::install::depth_exceeded(dir));
    }
    let rd = std::fs::read_dir(dir).map_err(|e| MindError::io(dir, e))?;
    for entry in rd {
        let entry = entry.map_err(|e| MindError::io(dir, e))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| MindError::io(&path, e))?;
        let ft = meta.file_type();
        // spec: IGN-10 -- the same exclusion the install copy applies, so what
        // is not installed is not hashed. A matching directory is skipped whole
        // and never descended into.
        let rel_path = path.strip_prefix(root).unwrap_or(&path);
        if ignore.is_ignored(rel_path, ft.is_dir()) {
            continue;
        }
        if ft.is_symlink() {
            // spec: LIFE-34 LIFE-35
            let target = std::fs::read_link(&path).map_err(|e| MindError::io(&path, e))?;
            let rel = os_bytes(rel_path.as_os_str()).into_owned();
            out.push((
                b'S',
                rel,
                Content::Link(os_bytes(target.as_os_str()).into_owned()),
            ));
        } else if ft.is_dir() {
            collect_files_at(root, &path, out, depth + 1, ignore)?;
        } else {
            // spec: LIFE-35 LIFE-65
            if !ft.is_file() {
                return Err(crate::install::not_regular_file(&path));
            }
            let rel = os_bytes(rel_path.as_os_str()).into_owned();
            out.push((file_tag(&meta), rel, Content::File(path)));
        }
    }
    Ok(())
}

/// The type tag a regular file is hashed under: `b'X'` when any execute bit
/// is set, else `b'F'` (LIFE-66). The install copy carries permission bits into
/// the store (spec/tooling.md), so an upstream `chmod +x` is a change the
/// installed item must pick up; folding the bit into the tag makes it one. A
/// non-executable file keeps the `b'F'` tag, so its hash is the value earlier
/// releases recorded. Always `b'F'` off unix, where there is no execute bit.
fn file_tag(meta: &std::fs::Metadata) -> u8 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 {
            return b'X';
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    b'F'
}

#[cfg(test)]
mod tests;

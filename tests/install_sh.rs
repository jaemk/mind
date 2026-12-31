//! Hermetic tests for `resources/install.sh`, the Linux/macOS one-line
//! installer. No network: `curl`, `uname`, and `gh` are stubbed by putting
//! fake scripts earlier on `PATH` (the fake-curl pattern established for
//! `evolve` in `src/commands/evolve.rs`), while the rest of `PATH` still resolves
//! to the real `sh`/`tar`/`sha256sum`/`mkdir`/`cp`/`chmod`/`install`/
//! `basename`/`cat`/`mktemp` utilities install.sh itself shells out to.
//!
//! The release helpers in `resources/` are checked here too: the target list
//! `publish-release.sh` expects, the formula `update-formula.sh` writes, and
//! the section `changelog-section.sh` extracts.
//!
//! Covers the C30/P1 fix: install.sh unconditionally requested the musl
//! Linux asset, which no published release up to and including v0.21.0
//! carries (confirmed via `git show v0.21.0:.github/workflows/release.yml`),
//! so every Linux install 404'd and died. install.sh now falls back to the
//! gnu leg, which every release publishes, when the musl asset 404s.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Serializes writing a fake executable against forking a child. A child
/// forked while another test thread holds a script open for writing inherits
/// that fd until it execs, and exec'ing the script in that window fails with
/// ETXTBSY. `sh` then skips the fake on `PATH` and runs the real `curl`,
/// which reaches the network and resolves the real latest release.
static EXEC_LOCK: Mutex<()> = Mutex::new(());

fn exec_lock() -> std::sync::MutexGuard<'static, ()> {
    EXEC_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `Command::output` with the fork taken under [`EXEC_LOCK`]. `spawn` returns
/// once the child has exec'd (and so closed the inherited fds), so the lock is
/// released before waiting on the child.
trait LockedOutput {
    fn locked_output(&mut self) -> std::io::Result<Output>;
}

impl LockedOutput for Command {
    fn locked_output(&mut self) -> std::io::Result<Output> {
        let child = {
            let _guard = exec_lock();
            self.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?
        };
        child.wait_with_output()
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn install_sh_path() -> PathBuf {
    repo_root().join("resources/install.sh")
}

fn release_yml_path() -> PathBuf {
    repo_root().join(".github/workflows/release.yml")
}

/// A fresh, uniquely-named scratch directory under the system temp dir,
/// mirroring the `mind-it-<pid>-<n>` convention `tests/cli/` uses.
/// Deleted when dropped.
struct ScratchDir(PathBuf);

fn scratch_dir(tag: &str) -> ScratchDir {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir =
        std::env::temp_dir().join(format!("mind-install-sh-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    ScratchDir(dir)
}

impl std::ops::Deref for ScratchDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for ScratchDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_exec(path: &Path, content: &str) {
    let _guard = exec_lock();
    std::fs::write(path, content).expect("write script");
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path).expect("stat script").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).expect("chmod script");
}

/// Package `content` as an executable `mind` binary inside a `.tar.gz`, via
/// the real `tar` binary (mirrors what the release workflow packages; purely
/// local filesystem work, no network).
fn build_asset_tarball(out_path: &Path, content: &[u8]) {
    let staging = scratch_dir("pkg");
    let bin = staging.join("mind");
    std::fs::write(&bin, content).expect("write mind binary");
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(&bin)
        .expect("stat staged binary")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&bin, perms).expect("chmod staged binary");

    let out = Command::new("tar")
        .arg("-czf")
        .arg(out_path)
        .arg("-C")
        .arg(&*staging)
        .arg("mind")
        .locked_output()
        .expect("spawn tar");
    assert!(out.status.success(), "tar packaging must succeed");
}

/// The SHA-256 utility this platform provides: GNU `sha256sum` on Linux, BSD
/// `shasum` on macOS. `install.sh` accepts either (it prefers `sha256sum` and
/// falls back to `shasum -a 256`), so the tests use whichever is present.
fn checksum_tool() -> &'static str {
    if which("sha256sum").is_some() {
        "sha256sum"
    } else {
        "shasum"
    }
}

fn sha256_of(path: &Path) -> String {
    let tool = checksum_tool();
    let mut cmd = Command::new(tool);
    if tool == "shasum" {
        cmd.args(["-a", "256"]);
    }
    let out = cmd
        .arg(path)
        .locked_output()
        .unwrap_or_else(|e| panic!("spawn {tool}: {e}"));
    assert!(out.status.success(), "{tool} must succeed on {path:?}");
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .expect("checksum output must start with the digest")
        .to_string()
}

/// Write a fake `curl` that serves canned responses out of `fixture_dir` and
/// appends every requested URL to `log_path` (one per line), never touching
/// the network:
/// - `.../releases/latest`   -> cats `fixture_dir/release.json` to stdout
/// - `...SHA256SUMS`         -> copies `fixture_dir/sums` to the `-o` dest
/// - anything else           -> copies `fixture_dir/assets/<basename>` to the
///   `-o` dest if it exists, else exits 22 (curl's `-f` HTTP-error exit
///   code), simulating a 404 for whichever asset the fixture omits.
fn write_fake_curl(bin_dir: &Path, fixture_dir: &Path, log_path: &Path) {
    let script = format!(
        "#!/bin/sh\n\
         LOG={log:?}\n\
         RELEASE_JSON={release:?}\n\
         SUMS={sums:?}\n\
         ASSETS_DIR={assets:?}\n\
         \n\
         url=\"\"\n\
         dest=\"\"\n\
         prev=\"\"\n\
         for a in \"$@\"; do\n\
         \tif [ \"$prev\" = \"-o\" ]; then\n\
         \t\tdest=\"$a\"\n\
         \tfi\n\
         \tcase \"$a\" in\n\
         \thttps://*) url=\"$a\" ;;\n\
         \tesac\n\
         \tprev=\"$a\"\n\
         done\n\
         printf '%s\\n' \"$url\" >> \"$LOG\"\n\
         \n\
         case \"$url\" in\n\
         */releases/latest)\n\
         \tcat \"$RELEASE_JSON\"\n\
         \texit 0\n\
         \t;;\n\
         *SHA256SUMS)\n\
         \tcp \"$SUMS\" \"$dest\"\n\
         \texit 0\n\
         \t;;\n\
         *)\n\
         \tfname=$(basename \"$url\")\n\
         \tif [ -f \"$ASSETS_DIR/$fname\" ]; then\n\
         \t\tcp \"$ASSETS_DIR/$fname\" \"$dest\"\n\
         \t\texit 0\n\
         \telse\n\
         \t\texit 22\n\
         \tfi\n\
         \t;;\n\
         esac\n",
        log = log_path,
        release = fixture_dir.join("release.json"),
        sums = fixture_dir.join("sums"),
        assets = fixture_dir.join("assets"),
    );
    write_exec(&bin_dir.join("curl"), &script);
}

/// A fake `uname` reporting Linux/x86_64, matching the `os`/`arch` values
/// install.sh feeds into its target-triple resolution.
fn write_fake_uname_linux_x86_64(bin_dir: &Path) {
    write_exec(
        &bin_dir.join("uname"),
        "#!/bin/sh\ncase \"$1\" in\n-s) echo Linux ;;\n-m) echo x86_64 ;;\nesac\n",
    );
}

/// A fake `gh` that always fails without touching the network. install.sh's
/// attestation check is soft (`if gh attestation verify ...; then ... else
/// ... fi`), so this deterministically exercises the "could not be verified,
/// continuing" branch instead of shelling out to a real `gh` that may be
/// installed on the machine running the test.
fn write_fake_gh_always_fails(bin_dir: &Path) {
    write_exec(&bin_dir.join("gh"), "#!/bin/sh\nexit 1\n");
}

/// Run `sh resources/install.sh` with `bin_dir` shadowing `curl`/`uname`/`gh`
/// at the FRONT of `PATH` (the rest of the real `PATH` stays available so
/// `mktemp`/`tar`/`sha256sum`/`mkdir`/`cp`/`chmod`/`install`/`basename`/`cat`
/// still resolve), installing into `install_dir`.
fn run_install_sh(bin_dir: &Path, install_dir: &Path) -> std::process::Output {
    let orig_path = std::env::var("PATH").unwrap_or_default();
    let new_path = format!("{}:{orig_path}", bin_dir.display());
    Command::new("sh")
        .arg(install_sh_path())
        .env("PATH", new_path)
        .env("MIND_INSTALL_DIR", install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .expect("spawn sh resources/install.sh")
}

/// A fake `uname` reporting Darwin/arm64 (Apple Silicon).
fn write_fake_uname_darwin_arm64(bin_dir: &Path) {
    write_exec(
        &bin_dir.join("uname"),
        "#!/bin/sh\ncase \"$1\" in\n-s) echo Darwin ;;\n-m) echo arm64 ;;\nesac\n",
    );
}

/// A fake `gh` that records every invocation's argv to `log_path` and exits
/// with `exit_code`. The recording is what proves the stub -- and not this
/// machine's real, network-capable `gh` -- is what install.sh actually ran.
fn write_fake_gh_logging(bin_dir: &Path, log_path: &Path, exit_code: i32) {
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {log:?}\nexit {exit_code}\n",
        log = log_path,
    );
    write_exec(&bin_dir.join("gh"), &script);
}

/// Like [`run_install_sh`] but pins `MIND_VERSION` instead of removing it, so
/// the `releases/latest` lookup is skipped entirely.
fn run_install_sh_pinned(
    bin_dir: &Path,
    install_dir: &Path,
    version: &str,
) -> std::process::Output {
    let orig_path = std::env::var("PATH").unwrap_or_default();
    let new_path = format!("{}:{orig_path}", bin_dir.display());
    Command::new("sh")
        .arg(install_sh_path())
        .env("PATH", new_path)
        .env("MIND_INSTALL_DIR", install_dir)
        .env("MIND_VERSION", version)
        .locked_output()
        .expect("spawn sh resources/install.sh")
}

/// Resolve `tool` against the ambient `PATH`, for building a restricted `PATH`
/// that contains only an explicit tool list (used to make `curl` genuinely
/// absent so the `wget` branch is reachable).
fn which(tool: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok()?;
    for dir in path.split(':').filter(|d| !d.is_empty()) {
        let candidate = Path::new(dir).join(tool);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Symlink each named tool from the ambient `PATH` into `bin_dir`, so a `PATH`
/// consisting of `bin_dir` alone still resolves the real utilities install.sh
/// shells out to -- and nothing else. Anything not listed (notably `curl` and
/// the real `gh`) is unreachable.
fn link_real_tools(bin_dir: &Path, tools: &[&str]) {
    // Always resolve the platform's checksum tool (sha256sum or shasum) on top
    // of the caller's list, so the restricted PATH matches what install.sh
    // looks for regardless of host.
    let checksum = checksum_tool();
    for tool in tools.iter().copied().chain(std::iter::once(checksum)) {
        let real = which(tool).unwrap_or_else(|| panic!("{tool} must exist on PATH for this test"));
        let dest = bin_dir.join(tool);
        if dest.exists() {
            continue;
        }
        std::os::unix::fs::symlink(&real, &dest)
            .unwrap_or_else(|e| panic!("symlink {real:?} -> {dest:?}: {e}"));
    }
}

/// A fake `wget` mirroring [`write_fake_curl`]'s canned-response behavior for
/// wget's argument shape (`-qO-` to stdout, `-qO <dest>` to a file). Exits 8
/// (wget's "server issued an error response") when the asset is absent.
fn write_fake_wget(bin_dir: &Path, fixture_dir: &Path, log_path: &Path) {
    let script = format!(
        "#!/bin/sh\n\
         [ \"$1\" != --version ] || exit 0\n\
         LOG={log:?}\n\
         RELEASE_JSON={release:?}\n\
         SUMS={sums:?}\n\
         ASSETS_DIR={assets:?}\n\
         \n\
         url=\"\"\n\
         dest=\"\"\n\
         tostdout=0\n\
         prev=\"\"\n\
         for a in \"$@\"; do\n\
         \tcase \"$a\" in\n\
         \t-qO-) tostdout=1 ;;\n\
         \thttps://*) url=\"$a\" ;;\n\
         \tesac\n\
         \tif [ \"$prev\" = \"-qO\" ]; then\n\
         \t\tdest=\"$a\"\n\
         \tfi\n\
         \tprev=\"$a\"\n\
         done\n\
         printf '%s\\n' \"$url\" >> \"$LOG\"\n\
         \n\
         case \"$url\" in\n\
         */releases/latest)\n\
         \tcat \"$RELEASE_JSON\"\n\
         \texit 0\n\
         \t;;\n\
         *SHA256SUMS)\n\
         \tif [ \"$tostdout\" = 1 ]; then cat \"$SUMS\"; else cp \"$SUMS\" \"$dest\"; fi\n\
         \texit 0\n\
         \t;;\n\
         *)\n\
         \tfname=${{url##*/}}\n\
         \tif [ -f \"$ASSETS_DIR/$fname\" ]; then\n\
         \t\tif [ \"$tostdout\" = 1 ]; then cat \"$ASSETS_DIR/$fname\"; else cp \"$ASSETS_DIR/$fname\" \"$dest\"; fi\n\
         \t\texit 0\n\
         \telse\n\
         \t\texit 8\n\
         \tfi\n\
         \t;;\n\
         esac\n",
        log = log_path,
        release = fixture_dir.join("release.json"),
        sums = fixture_dir.join("sums"),
        assets = fixture_dir.join("assets"),
    );
    write_exec(&bin_dir.join("wget"), &script);
}

/// The real utilities install.sh shells out to, for the restricted-`PATH` run.
/// Deliberately excludes `curl` and `gh`.
const REAL_TOOLS: &[&str] = &[
    "sed", "head", "mktemp", "awk", "tar", "mkdir", "cp", "chmod", "rm", "cat", "install",
    // `tar -xzf` forks gzip.
    "sleep", "mv",
    "gzip", // The fake curl script's asset-matching arm shells out to `basename`.
    "basename",
];

/// A per-test fixture: a scratch dir with `bin/`, `assets/`, a request log, and
/// a canned `release.json` naming `version`.
struct Fixture {
    dir: ScratchDir,
    bin_dir: PathBuf,
    assets_dir: PathBuf,
    log_path: PathBuf,
    install_dir: PathBuf,
    version: String,
}

impl Fixture {
    fn new(tag: &str, version: &str) -> Fixture {
        let dir = scratch_dir(tag);
        let bin_dir = dir.join("bin");
        let assets_dir = dir.join("assets");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&assets_dir).unwrap();
        std::fs::write(
            dir.join("release.json"),
            format!(r#"{{"tag_name": "v{version}"}}"#),
        )
        .unwrap();
        Fixture {
            log_path: dir.join("urls.log"),
            install_dir: dir.join("install"),
            bin_dir,
            assets_dir,
            version: version.to_string(),
            dir,
        }
    }

    fn asset_name(&self, triple: &str) -> String {
        format!("mind-{}-{triple}.tar.gz", self.version)
    }

    /// Package an asset for `triple` into `assets/` and return its name.
    fn publish(&self, triple: &str, payload: &[u8]) -> String {
        let name = self.asset_name(triple);
        build_asset_tarball(&self.assets_dir.join(&name), payload);
        name
    }

    /// Write a `SHA256SUMS` fixture listing each named asset's real digest.
    fn publish_sums(&self, names: &[&str]) {
        let mut body = String::new();
        for name in names {
            let digest = sha256_of(&self.assets_dir.join(name));
            body.push_str(&format!("{digest}  {name}\n"));
        }
        std::fs::write(self.dir.join("sums"), body).unwrap();
    }

    /// Write a `SHA256SUMS` fixture with explicit (possibly wrong) digests.
    fn publish_sums_raw(&self, entries: &[(&str, &str)]) {
        let mut body = String::new();
        for (digest, name) in entries {
            body.push_str(&format!("{digest}  {name}\n"));
        }
        std::fs::write(self.dir.join("sums"), body).unwrap();
    }

    fn requested(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }
}

#[test]
// spec: STO-71
fn install_sh_fallback_note_names_the_version_and_the_gnu_retry() {
    // STO-71 requires the fallback to "print a note naming the version and the
    // fallback before retrying". Neither original test asserted the note at
    // all, so its wording (the only signal a user gets that the leg changed)
    // was unverified.
    let fx = Fixture::new("fallback-note", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let gnu = fx.publish("x86_64-unknown-linux-gnu", b"GNU");
    fx.publish_sums(&[&gnu]);

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        out.status.success(),
        "install must succeed via the fallback"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("musl asset unavailable for 9.9.9, retrying with gnu"),
        "the fallback note must name both the resolved version and the leg it \
         retries with: {stdout}"
    );
}

#[test]
// spec: STO-71
fn install_sh_fallback_fires_exactly_once_and_never_loops() {
    // STO-71: "The fallback triggers only on Linux and only when the failed
    // asset was the musl one (so it fires exactly once, never loops)". With
    // BOTH legs absent, the script must make exactly two asset requests and
    // then die -- not retry the gnu leg repeatedly, and not fall back from gnu
    // to anything else.
    let fx = Fixture::new("fallback-once", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    // No assets published at all, and no SHA256SUMS is ever reached.
    std::fs::write(fx.dir.join("sums"), "").unwrap();

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        !out.status.success(),
        "with neither leg published the install must fail: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    let musl = fx.asset_name("x86_64-unknown-linux-musl");
    let gnu = fx.asset_name("x86_64-unknown-linux-gnu");
    let log = fx.requested();
    let asset_requests: Vec<&str> = log.lines().filter(|l| l.contains(".tar.gz")).collect();
    assert_eq!(
        asset_requests.len(),
        2,
        "exactly two asset requests (musl, then one gnu retry) -- no loop: {log:?}"
    );
    assert!(
        asset_requests[0].contains(&musl),
        "the first request must be the musl leg: {log:?}"
    );
    assert!(
        asset_requests[1].contains(&gnu),
        "the single retry must be the gnu leg: {log:?}"
    );

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("download failed") && stderr.contains(&gnu),
        "the final error must name the gnu URL that also failed, not the \
         original musl one: {stderr}"
    );
    assert!(
        !fx.install_dir.join("mind").exists(),
        "nothing may be installed when every leg 404s"
    );
}

#[test]
// spec: STO-71
fn install_sh_does_not_fall_back_on_macos() {
    // STO-71 scopes the fallback to Linux. On Darwin a failed download must be
    // a hard error with no second request: there is no `aarch64-apple-darwin`
    // gnu leg to retry, and requesting one would be a guaranteed second 404.
    let fx = Fixture::new("no-fallback-darwin", "9.9.9");
    write_fake_uname_darwin_arm64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    std::fs::write(fx.dir.join("sums"), "").unwrap();

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        !out.status.success(),
        "a 404 on macOS must be fatal: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    let log = fx.requested();
    let asset_requests: Vec<&str> = log.lines().filter(|l| l.contains(".tar.gz")).collect();
    assert_eq!(
        asset_requests.len(),
        1,
        "macOS must make exactly one asset request and stop: {log:?}"
    );
    assert!(
        asset_requests[0].contains(&fx.asset_name("aarch64-apple-darwin")),
        "the single request must be the darwin asset: {log:?}"
    );
    assert!(
        !log.contains("linux-gnu"),
        "the Linux gnu fallback must never fire on macOS: {log:?}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("retrying with gnu"),
        "the fallback note must not be printed on macOS: {stdout}"
    );
}

#[test]
// spec: STO-71
fn install_sh_verifies_the_checksum_of_the_asset_it_actually_downloaded() {
    // The fallback rebinds `asset`; if it did not, the SHA256SUMS lookup and
    // the digest comparison would be done against the musl name while the gnu
    // bytes sat on disk. Publish a gnu asset whose SHA256SUMS entry is WRONG:
    // the install must abort on a checksum mismatch naming the gnu asset, and
    // install nothing.
    let fx = Fixture::new("fallback-checksum", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let gnu = fx.publish("x86_64-unknown-linux-gnu", b"GNU-TAMPERED");
    fx.publish_sums_raw(&[(
        "0000000000000000000000000000000000000000000000000000000000000000",
        &gnu,
    )]);

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        !out.status.success(),
        "a checksum mismatch on the fallback asset must be fatal: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("checksum mismatch") && stderr.contains(&gnu),
        "the failure must be a checksum mismatch naming the gnu asset that was \
         actually downloaded: {stderr}"
    );
    assert!(
        !fx.install_dir.join("mind").exists(),
        "a checksum mismatch must install nothing"
    );
}

#[test]
// spec: STO-71
fn install_sh_fallback_requires_a_sha256sums_entry_for_the_gnu_asset() {
    // The complementary half of the rebinding check: SHA256SUMS lists only the
    // musl entry. Because `asset` was rebound to the gnu name, the exact-match
    // awk lookup finds nothing and the install aborts naming the gnu asset. If
    // `asset` had NOT been rebound, the musl entry would be found and compared
    // against the gnu bytes -- a mismatch, but for the wrong reason, and a
    // deliberately substituted musl entry would validate gnu bytes.
    let fx = Fixture::new("fallback-sums-entry", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let gnu = fx.publish("x86_64-unknown-linux-gnu", b"GNU");
    let gnu_digest = sha256_of(&fx.assets_dir.join(&gnu));
    let musl = fx.asset_name("x86_64-unknown-linux-musl");
    // Only a musl row, carrying the GNU payload's real digest: the only way
    // this install can succeed is by looking the digest up under the stale
    // musl name.
    fx.publish_sums_raw(&[(&gnu_digest, &musl)]);

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        !out.status.success(),
        "the digest must be looked up under the gnu asset name: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("SHA256SUMS has no entry for") && stderr.contains(&gnu),
        "the failure must name the missing gnu entry: {stderr}"
    );
    assert!(
        !fx.install_dir.join("mind").exists(),
        "nothing may be installed when the digest cannot be looked up"
    );
}

#[test]
// spec: STO-71
fn install_sh_pinned_version_skips_the_release_lookup_and_still_falls_back() {
    // `MIND_VERSION` short-circuits the `releases/latest` request, so the whole
    // "served from main, resolved from the latest release" rationale is
    // bypassed -- but the fallback must still work, because a pinned OLD
    // version is precisely the case where the musl leg is missing.
    let fx = Fixture::new("pinned-fallback", "0.21.0");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let gnu = fx.publish("x86_64-unknown-linux-gnu", b"OLD-GNU");
    fx.publish_sums(&[&gnu]);

    let out = run_install_sh_pinned(&fx.bin_dir, &fx.install_dir, "0.21.0");
    assert!(
        out.status.success(),
        "a pinned version must still reach the gnu fallback\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let log = fx.requested();
    assert!(
        !log.contains("releases/latest"),
        "MIND_VERSION must suppress the latest-release lookup entirely: {log:?}"
    );
    assert_eq!(
        std::fs::read(fx.install_dir.join("mind")).unwrap(),
        b"OLD-GNU",
        "the pinned version's gnu payload must be what lands on disk"
    );
}

#[test]
fn install_sh_attestation_check_runs_the_stubbed_gh_not_the_real_one() {
    // The `gh` stub is what keeps this suite network-free: install.sh's
    // provenance step shells out to `gh attestation verify`, which on a
    // developer machine with a real `gh` installed would reach GitHub. Record
    // the stub's argv and assert install.sh actually invoked THAT binary, with
    // the downloaded tarball and the jaemk/mind repo -- so a future PATH
    // change that let the real `gh` through is caught here.
    let fx = Fixture::new("gh-stub-fails", "9.9.9");
    let gh_log = fx.dir.join("gh.log");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_logging(&fx.bin_dir, &gh_log, 1);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let musl = fx.publish("x86_64-unknown-linux-musl", b"MUSL");
    fx.publish_sums(&[&musl]);

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        out.status.success(),
        "a failed provenance check is soft and must not fail the install: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded = std::fs::read_to_string(&gh_log)
        .expect("install.sh must have invoked the stubbed gh, not the real one");
    assert!(
        recorded.contains("attestation verify"),
        "the stub must have received the attestation subcommand: {recorded:?}"
    );
    assert!(
        recorded.contains("--repo jaemk/mind"),
        "the stub must have received the repo argument: {recorded:?}"
    );
    assert!(
        recorded.contains(&musl),
        "the stub must have been handed the downloaded tarball: {recorded:?}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("build provenance could not be verified (continuing)"),
        "a failed soft check must say so on stderr and continue: {stderr}"
    );
}

#[test]
fn install_sh_reports_verified_provenance_when_gh_succeeds() {
    // The other side of the soft check: a `gh` that exits 0 produces the
    // positive note. Only the failing branch was exercised before, so a
    // wording or logic inversion in the success arm was invisible.
    let fx = Fixture::new("gh-stub-ok", "9.9.9");
    let gh_log = fx.dir.join("gh.log");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_logging(&fx.bin_dir, &gh_log, 0);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let musl = fx.publish("x86_64-unknown-linux-musl", b"MUSL");
    fx.publish_sums(&[&musl]);

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(out.status.success(), "install must succeed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("build provenance verified"),
        "a successful soft check must report it: {stdout}"
    );
    assert!(
        !stdout.contains("could not be verified"),
        "the failure note must not also appear: {stdout}"
    );
}

#[test]
// spec: STO-71
fn install_sh_falls_back_over_wget_when_curl_is_absent() {
    // install.sh's downloader is curl-or-wget, but every existing test stubs
    // curl, so the wget arm of `fetch`/`fetch_to` -- and therefore the whole
    // fallback path over wget -- had never run. `PATH` here is a restricted
    // directory holding only the real utilities install.sh needs plus fake
    // `uname`/`wget`: `curl` and `gh` are genuinely absent, which also proves
    // the run cannot reach the network by either route.
    let fx = Fixture::new("wget-fallback", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_wget(&fx.bin_dir, &fx.dir, &fx.log_path);

    let gnu = fx.publish("x86_64-unknown-linux-gnu", b"WGET-GNU");
    fx.publish_sums(&[&gnu]);

    let sh = which("sh").expect("sh must exist on PATH");
    let out = Command::new(&sh)
        .arg(install_sh_path())
        .env("PATH", fx.bin_dir.display().to_string())
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .expect("spawn sh resources/install.sh under a restricted PATH");
    assert!(
        out.status.success(),
        "install.sh must work with wget only\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(fx.install_dir.join("mind")).unwrap(),
        b"WGET-GNU",
        "the gnu payload fetched over wget must land on disk"
    );

    let log = fx.requested();
    assert!(
        log.contains("releases/latest"),
        "the version lookup must have gone through the wget arm of fetch(): {log:?}"
    );
    assert!(
        log.contains(&fx.asset_name("x86_64-unknown-linux-musl")),
        "the musl leg must be attempted first over wget too: {log:?}"
    );
    assert!(
        log.contains(&gnu),
        "the gnu retry must happen over wget too: {log:?}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("build provenance"),
        "with no gh on PATH the provenance step must be skipped silently: {stdout}"
    );
    // bash as `sh` reports a background job that a signal ended.
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

#[test]
// spec: STO-74
fn install_sh_fetch_to_refuses_without_curl_or_wget() {
    // `fetch` (used for the `releases/latest` lookup) already refuses cleanly
    // when neither curl nor wget is on PATH. `fetch_to` (used for the asset and
    // SHA256SUMS downloads) is the one that mattered less obviously: it is
    // reachable WITHOUT going through `fetch` at all when `MIND_VERSION` is
    // set, since that short-circuits the `releases/latest` lookup entirely.
    // `PATH` here is a restricted directory holding only the real utilities
    // install.sh needs plus a fake `uname`: curl, wget, and gh are genuinely
    // absent, so this run provably cannot reach the network by any route, and
    // `fetch_to` is the first (and only) downloader call.
    let fx = Fixture::new("no-downloader", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);

    let sh = which("sh").expect("sh must exist on PATH");
    let out = Command::new(&sh)
        .arg(install_sh_path())
        .env("PATH", fx.bin_dir.display().to_string())
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env("MIND_VERSION", "9.9.9")
        .locked_output()
        .expect("spawn sh resources/install.sh under a restricted PATH");

    assert!(
        !out.status.success(),
        "install.sh must fail with no downloader on PATH"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("need curl or GNU wget on PATH"),
        "fetch_to must refuse with the same message fetch() uses, not an \
         opaque download failure: stderr: {stderr}"
    );
    assert!(
        !stderr.contains("download failed:"),
        "the real cause (no downloader) must not be masked by a generic \
         download-failed message: stderr: {stderr}"
    );
    assert!(
        !fx.install_dir.join("mind").exists(),
        "nothing must be installed when there is no downloader"
    );
}

#[test]
// spec: STO-74
fn install_sh_fetch_refuses_without_curl_or_wget_when_version_is_not_pinned() {
    // The counterpart to `install_sh_fetch_to_refuses_without_curl_or_wget`:
    // with `MIND_VERSION` unset, the `releases/latest` lookup would be the
    // first download. The missing downloader is the only error reported.
    let fx = Fixture::new("no-downloader-unpinned", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);

    let sh = which("sh").expect("sh must exist on PATH");
    let out = Command::new(&sh)
        .arg(install_sh_path())
        .env("PATH", fx.bin_dir.display().to_string())
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .expect("spawn sh resources/install.sh under a restricted PATH");

    assert!(
        !out.status.success(),
        "install.sh must fail with no downloader on PATH and no pinned version"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr.trim_end(),
        "mind-install: need curl or GNU wget on PATH"
    );
    assert_eq!(
        fx.requested(),
        "",
        "no request can have been logged: there is no curl or wget stub to log \
         one, so any content here would mean install.sh reached a real \
         downloader"
    );
    assert!(
        !fx.install_dir.join("mind").exists(),
        "nothing must be installed when there is no downloader"
    );
}

#[test]
// spec: STO-74
fn install_sh_refuses_a_busybox_wget() {
    let fx = Fixture::new("busybox-wget", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_exec(
        &fx.bin_dir.join("wget"),
        "#!/bin/sh\necho \"wget: unrecognized option: ${1#--}\" >&2\nexit 1\n",
    );
    let out = Command::new(which("sh").unwrap())
        .arg(install_sh_path())
        .env("PATH", &fx.bin_dir)
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        "mind-install: need curl or GNU wget on PATH"
    );
}

#[test]
// spec: STO-101
fn install_sh_cut_short_runs_nothing() {
    let script = std::fs::read_to_string(install_sh_path()).unwrap();
    let fx = Fixture::new("cut-short", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    let musl = fx.publish("x86_64-unknown-linux-musl", b"MUSL");
    fx.publish_sums(&[&musl]);
    let path = format!(
        "{}:{}",
        fx.bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // Cut after a whole line, where the text so far would otherwise run.
    let lines: Vec<&str> = script.split_inclusive('\n').collect();
    let first = lines.iter().position(|l| l.trim() == "{").unwrap() + 1;
    assert!(
        lines[..first]
            .iter()
            .all(|l| l.starts_with('#') || matches!(l.trim(), "" | "set -eu" | "{")),
        "only comments and `set` may come before the brace"
    );
    for end in [first, lines.len() / 2, lines.len() - 1] {
        let cut = fx.dir.join("cut.sh");
        std::fs::write(&cut, lines[..end].concat()).unwrap();
        let out = Command::new("sh")
            .arg(&cut)
            .env("PATH", &path)
            .env("MIND_INSTALL_DIR", &fx.install_dir)
            .env_remove("MIND_VERSION")
            .locked_output()
            .unwrap();
        assert!(!out.status.success(), "cut at line {end}");
        assert_eq!(fx.requested(), "", "cut at line {end}");
        assert!(!fx.install_dir.exists(), "cut at line {end}");
    }
}

#[test]
// spec: STO-101
fn install_sh_interrupted_removes_its_temp_dir() {
    let fx = Fixture::new("interrupted", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    // The download records the directory it is to write to (the last argument
    // is the file) and signals the shell that runs the script. `TMPDIR` does
    // not say where that is: the `mktemp` of macOS ignores it.
    let seen = fx.dir.join("seen");
    write_exec(
        &fx.bin_dir.join("curl"),
        &format!(
            "#!/bin/sh\nfor dest in \"$@\"; do :; done\ndir=$(dirname \"$dest\")\n\
             [ -d \"$dir\" ] && printf '%s' \"$dir\" > {seen:?}\n\
             kill -TERM \"$PPID\"\nexit 0\n"
        ),
    );
    let out = run_install_sh_pinned(&fx.bin_dir, &fx.install_dir, "9.9.9");
    assert!(!out.status.success());
    let tmp =
        std::fs::read_to_string(&seen).expect("the script had a temp dir when it was interrupted");
    assert!(!Path::new(&tmp).exists(), "{tmp} is left");
    assert!(!fx.install_dir.exists());
}

#[test]
fn install_sh_prefers_curl_over_wget_when_both_are_present() {
    // `fetch`/`fetch_to` both pick curl first (`if command -v curl ... elif
    // command -v wget ...`), but no existing test puts BOTH a working curl and
    // a working wget on `PATH` at once: every curl-path test relies on
    // whatever wget may or may not be reachable further down the *inherited*
    // PATH (never asserted either way), and the dedicated wget test makes curl
    // genuinely absent rather than present-but-unused. Here both are stubbed,
    // each logging to its OWN file, on a restricted, isolated PATH: if the
    // preference ever flipped (or a future refactor tried both, or fell
    // through to wget for the asset/sums calls even though curl succeeded for
    // the version lookup), the wget log would be non-empty.
    let fx = Fixture::new("both-present", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    let wget_log = fx.dir.join("wget_urls.log");
    write_fake_wget(&fx.bin_dir, &fx.dir, &wget_log);

    let musl = fx.publish("x86_64-unknown-linux-musl", b"BOTH-PRESENT-MUSL");
    fx.publish_sums(&[&musl]);

    let sh = which("sh").expect("sh must exist on PATH");
    let out = Command::new(&sh)
        .arg(install_sh_path())
        .env("PATH", fx.bin_dir.display().to_string())
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .expect("spawn sh resources/install.sh under a restricted PATH");

    assert!(
        out.status.success(),
        "install must succeed with both downloaders present\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(fx.install_dir.join("mind")).unwrap(),
        b"BOTH-PRESENT-MUSL",
        "the payload fetched over curl must land on disk"
    );

    let curl_log = fx.requested();
    assert!(
        curl_log.contains("releases/latest"),
        "the version lookup (fetch) must go over curl: {curl_log:?}"
    );
    assert!(
        curl_log.contains(&musl),
        "the asset download (fetch_to) must go over curl: {curl_log:?}"
    );
    assert!(
        curl_log.contains("SHA256SUMS"),
        "the SHA256SUMS download (fetch_to) must go over curl: {curl_log:?}"
    );
    assert!(
        !wget_log.exists(),
        "wget must never be invoked when curl is present on PATH: found {wget_log:?}"
    );
}

#[test]
fn install_sh_uses_curl_when_wget_is_genuinely_absent() {
    // The mirror image of `install_sh_falls_back_over_wget_when_curl_is_absent`:
    // that test proves the wget arm works with curl genuinely absent. This
    // proves the curl arm works with wget genuinely absent -- every OTHER
    // curl-path test in this suite prepends the stub dir to the inherited
    // PATH, so real wget's presence or absence is never controlled. Here PATH
    // is exactly the restricted directory: wget is not on it at all.
    let fx = Fixture::new("curl-only", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let musl = fx.publish("x86_64-unknown-linux-musl", b"CURL-ONLY-MUSL");
    fx.publish_sums(&[&musl]);

    let sh = which("sh").expect("sh must exist on PATH");
    let out = Command::new(&sh)
        .arg(install_sh_path())
        .env("PATH", fx.bin_dir.display().to_string())
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .expect("spawn sh resources/install.sh under a restricted PATH");

    assert!(
        out.status.success(),
        "install.sh must work with curl only\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(fx.install_dir.join("mind")).unwrap(),
        b"CURL-ONLY-MUSL",
        "the payload fetched over curl must land on disk"
    );

    let log = fx.requested();
    assert!(
        log.contains("releases/latest"),
        "the version lookup must have gone through the curl arm of fetch(): {log:?}"
    );
    assert!(
        log.contains(&musl),
        "the asset download must have gone through the curl arm of fetch_to(): {log:?}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("build provenance"),
        "with no gh on PATH the provenance step must be skipped silently: {stdout}"
    );
}

#[test]
fn install_sh_rejects_an_unsupported_os_and_arch_before_any_request() {
    // The two hard-refusal arms of the target-triple resolution. Both must
    // fire before a single network request is made.
    for (os, arch, needle) in [
        ("Plan9", "x86_64", "unsupported OS"),
        ("Linux", "riscv64", "unsupported architecture"),
    ] {
        let fx = Fixture::new("unsupported", "9.9.9");
        write_exec(
            &fx.bin_dir.join("uname"),
            &format!("#!/bin/sh\ncase \"$1\" in\n-s) echo {os} ;;\n-m) echo {arch} ;;\nesac\n"),
        );
        write_fake_gh_always_fails(&fx.bin_dir);
        write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

        let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
        assert!(!out.status.success(), "{os}/{arch} must be refused");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(needle),
            "{os}/{arch} must be refused with '{needle}': {stderr}"
        );
        assert_eq!(
            fx.requested(),
            "",
            "the refusal must happen before any request for {os}/{arch}"
        );
    }
}

#[test]
// spec: STO-83
fn install_sh_requests_the_intel_macos_asset() {
    // Intel macOS resolves to the `x86_64-apple-darwin` leg. The fake curl
    // serves no asset, so the run fails after the one request.
    let fx = Fixture::new("intel-mac", "9.9.9");
    write_exec(
        &fx.bin_dir.join("uname"),
        "#!/bin/sh\ncase \"$1\" in\n-s) echo Darwin ;;\n-m) echo x86_64 ;;\nesac\n",
    );
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    std::fs::write(fx.dir.join("sums"), "").unwrap();

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(!out.status.success());
    let log = fx.requested();
    let asset_requests: Vec<&str> = log.lines().filter(|l| l.contains(".tar.gz")).collect();
    assert_eq!(asset_requests.len(), 1, "{log:?}");
    assert!(
        asset_requests[0].contains(&fx.asset_name("x86_64-apple-darwin")),
        "{log:?}"
    );
}

#[test]
// spec: STO-71
fn install_sh_aarch64_linux_prefers_musl_and_falls_back_to_its_own_arch_gnu() {
    // The fallback rebuilds the triple from `arch_part`, so on aarch64 it must
    // retry `aarch64-unknown-linux-gnu` -- not the hard-coded x86_64 leg the
    // other tests all exercise.
    let fx = Fixture::new("aarch64-fallback", "9.9.9");
    write_exec(
        &fx.bin_dir.join("uname"),
        "#!/bin/sh\ncase \"$1\" in\n-s) echo Linux ;;\n-m) echo aarch64 ;;\nesac\n",
    );
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let gnu = fx.publish("aarch64-unknown-linux-gnu", b"ARM-GNU");
    fx.publish_sums(&[&gnu]);

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        out.status.success(),
        "aarch64 must reach its own gnu leg\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let log = fx.requested();
    assert!(
        log.contains(&fx.asset_name("aarch64-unknown-linux-musl")),
        "the aarch64 musl leg must be tried first: {log:?}"
    );
    assert!(
        log.contains(&gnu),
        "the retry must use the aarch64 gnu leg: {log:?}"
    );
    assert!(
        !log.contains("x86_64"),
        "an aarch64 host must never request an x86_64 asset: {log:?}"
    );
}

#[test]
// spec: STO-71
fn install_sh_falls_back_to_gnu_when_musl_asset_404s_on_linux() {
    // Reproduces C30/P1: the musl leg is not published on every release, so
    // the first request 404s; install.sh must retry the gnu leg (which every
    // release carries) rather than dying outright.
    let fixture = scratch_dir("fixture-fallback");
    let bin_dir = fixture.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let assets_dir = fixture.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let log_path = fixture.join("urls.log");

    write_fake_uname_linux_x86_64(&bin_dir);
    write_fake_gh_always_fails(&bin_dir);
    write_fake_curl(&bin_dir, &fixture, &log_path);

    let version = "9.9.9";
    std::fs::write(
        fixture.join("release.json"),
        format!(r#"{{"tag_name": "v{version}"}}"#),
    )
    .unwrap();

    let gnu_asset_name = format!("mind-{version}-x86_64-unknown-linux-gnu.tar.gz");
    let musl_asset_name = format!("mind-{version}-x86_64-unknown-linux-musl.tar.gz");
    // The musl asset is intentionally NOT written into assets/, so the fake
    // curl 404s it, exactly like the currently-published releases do.
    let gnu_asset_path = assets_dir.join(&gnu_asset_name);
    build_asset_tarball(&gnu_asset_path, b"GNU-BUILD-CONTENT");
    let gnu_digest = sha256_of(&gnu_asset_path);
    std::fs::write(
        fixture.join("sums"),
        format!("{gnu_digest}  {gnu_asset_name}\n"),
    )
    .unwrap();

    let install_dir = fixture.join("install");
    let out = run_install_sh(&bin_dir, &install_dir);
    assert!(
        out.status.success(),
        "install.sh must succeed via the gnu fallback\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let installed = install_dir.join("mind");
    assert!(
        installed.is_file(),
        "installed binary must exist at {installed:?}"
    );
    let installed_content = std::fs::read(&installed).unwrap();
    assert_eq!(
        installed_content, b"GNU-BUILD-CONTENT",
        "the installed binary must be the gnu asset's payload"
    );

    let log = std::fs::read_to_string(&log_path).unwrap();
    let musl_idx = log
        .find(&musl_asset_name)
        .unwrap_or_else(|| panic!("install.sh must have attempted the musl asset first: {log}"));
    let gnu_idx = log.find(&gnu_asset_name).unwrap_or_else(|| {
        panic!("install.sh must have retried with the gnu asset after the musl 404: {log}")
    });
    assert!(
        musl_idx < gnu_idx,
        "the musl attempt must precede the gnu retry in the request log: {log:?}"
    );
}

#[test]
// spec: STO-71
fn install_sh_uses_musl_directly_when_available_no_gnu_request() {
    // When the musl asset IS published (a future release with the musl leg
    // built), install.sh must not fall back at all: no gnu request should
    // ever be made.
    let fixture = scratch_dir("fixture-musl-ok");
    let bin_dir = fixture.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let assets_dir = fixture.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let log_path = fixture.join("urls.log");

    write_fake_uname_linux_x86_64(&bin_dir);
    write_fake_gh_always_fails(&bin_dir);
    write_fake_curl(&bin_dir, &fixture, &log_path);

    let version = "9.9.9";
    std::fs::write(
        fixture.join("release.json"),
        format!(r#"{{"tag_name": "v{version}"}}"#),
    )
    .unwrap();

    let musl_asset_name = format!("mind-{version}-x86_64-unknown-linux-musl.tar.gz");
    let musl_asset_path = assets_dir.join(&musl_asset_name);
    build_asset_tarball(&musl_asset_path, b"MUSL-BUILD-CONTENT");
    let musl_digest = sha256_of(&musl_asset_path);
    std::fs::write(
        fixture.join("sums"),
        format!("{musl_digest}  {musl_asset_name}\n"),
    )
    .unwrap();

    let install_dir = fixture.join("install");
    let out = run_install_sh(&bin_dir, &install_dir);
    assert!(
        out.status.success(),
        "install.sh must succeed via the direct musl download\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let installed = install_dir.join("mind");
    assert!(
        installed.is_file(),
        "installed binary must exist at {installed:?}"
    );
    let installed_content = std::fs::read(&installed).unwrap();
    assert_eq!(
        installed_content, b"MUSL-BUILD-CONTENT",
        "the installed binary must be the musl asset's payload"
    );

    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(
        log.contains(&musl_asset_name),
        "install.sh must have requested the musl asset: {log:?}"
    );
    let gnu_asset_name = format!("mind-{version}-x86_64-unknown-linux-gnu.tar.gz");
    assert!(
        !log.contains(&gnu_asset_name),
        "install.sh must NOT request the gnu asset when the musl asset succeeds: {log:?}"
    );
}

/// Parse a single `LABEL) VAR="value" ;;` case-arm line into `(VAR, value)`.
fn parse_case_assignment(body: &str) -> Option<(String, String)> {
    let (var, rest) = body.split_once('=')?;
    let var = var.trim();
    let rest = rest.trim();
    if var.is_empty() || !var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let rest = rest.strip_prefix('"')?;
    let val = rest.strip_suffix('"')?;
    Some((var.to_string(), val.to_string()))
}

/// Parse the reachable `os_part`/`arch_part` case arms out of install.sh's
/// own text, cross it with any
/// `target="${arch_part}-<suffix>"` assignment beyond the initial formula
/// (a fallback/retry target, e.g. the C30/P1 gnu retry), and return every
/// target triple install.sh can end up requesting from GitHub. Pure text
/// parsing: no subprocess, no network.
fn install_sh_reachable_targets(script: &str) -> BTreeSet<String> {
    let mut os_parts = BTreeSet::new();
    let mut arch_parts = BTreeSet::new();
    for line in script.lines() {
        let line = line.trim();
        let Some(body) = line.strip_suffix(";;") else {
            continue;
        };
        let body = body.trim();
        let Some(paren_idx) = body.find(')') else {
            continue;
        };
        let assign = body[paren_idx + 1..].trim();
        let Some((var, val)) = parse_case_assignment(assign) else {
            continue;
        };
        match var.as_str() {
            "os_part" => {
                os_parts.insert(val);
            }
            "arch_part" => {
                arch_parts.insert(val);
            }
            _ => {}
        }
    }
    assert!(
        !os_parts.is_empty() && !arch_parts.is_empty(),
        "found no os_part/arch_part case arms; install.sh's case-statement \
         structure changed and this parser must be updated: os_parts={os_parts:?} arch_parts={arch_parts:?}"
    );

    let mut targets: BTreeSet<String> = BTreeSet::new();
    for os in &os_parts {
        for arch in &arch_parts {
            targets.insert(format!("{arch}-{os}"));
        }
    }
    // Any further `target="${arch_part}-<suffix>"` assignment beyond the
    // initial formula (`target="${arch_part}-${os_part}"`) is a fallback/
    // retry target, reachable for every known arch_part.
    for line in script.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("target=\"${arch_part}-") else {
            continue;
        };
        let Some(end) = rest.find('"') else {
            continue;
        };
        let suffix = &rest[..end];
        if suffix == "${os_part}" {
            continue; // the initial formula line, not a fallback
        }
        for arch in &arch_parts {
            targets.insert(format!("{arch}-{suffix}"));
        }
    }

    targets
}

/// Parse the `target:` entries out of the release workflow's build matrix.
fn release_matrix_targets(yaml: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in yaml.lines() {
        if let Some(val) = line.trim().strip_prefix("- target:") {
            let val = val.trim();
            if !val.is_empty() {
                out.insert(val.to_string());
            }
        }
    }
    out
}

#[test]
// spec: STO-71
fn install_sh_reachable_targets_are_all_published_by_the_release_matrix() {
    // This is the general drift guard the C30/P1 bug demonstrates the need
    // for: install.sh's asset requests and the release workflow's actual
    // build matrix can silently diverge (a target renamed or dropped on one
    // side but not the other), and that divergence is a 100%-failure bug that
    // produces no diagnostic beyond a bare "download failed" (curl -fsSL).
    let script = std::fs::read_to_string(install_sh_path()).expect("read resources/install.sh");
    let yaml =
        std::fs::read_to_string(release_yml_path()).expect("read .github/workflows/release.yml");

    let install_targets = install_sh_reachable_targets(&script);
    let matrix_targets = release_matrix_targets(&yaml);
    assert!(
        matrix_targets.len() >= 3,
        "found only {} target: entries in the release matrix; the parser or \
         workflow layout likely changed: {matrix_targets:?}",
        matrix_targets.len()
    );

    // Lock down the exact set install.sh can reach today, so a change to
    // either file's target logic is caught even in the case where it happens
    // to remain a (now smaller, or now different) subset.
    let expected: BTreeSet<String> = [
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(
        install_targets, expected,
        "install.sh's reachable target-triple set changed; update this test's \
         expectation deliberately if that was intended"
    );

    let missing: Vec<_> = install_targets
        .difference(&matrix_targets)
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "install.sh can request target triple(s) {missing:?} that the release \
         build matrix (.github/workflows/release.yml) does not publish -- this \
         is exactly the C30/P1 class of drift (the release asset set and \
         install.sh's requests silently diverging)"
    );
}

#[test]
// spec: STO-89
fn install_sh_refuses_a_version_that_is_not_a_release_tag_before_any_download() {
    for bad in [
        "1.0.0/../../x",
        "../x",
        "1.0.0?a=b",
        "1.0.0#frag",
        "1..0",
        ".1.0",
        "-1.0",
        "1.0 0",
    ] {
        let fx = Fixture::new("bad-pinned-version", "1.0.0");
        write_fake_uname_linux_x86_64(&fx.bin_dir);
        write_fake_gh_always_fails(&fx.bin_dir);
        write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

        let out = run_install_sh_pinned(&fx.bin_dir, &fx.install_dir, bad);
        assert!(!out.status.success(), "{bad:?} must be refused");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("invalid version"),
            "{bad:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(fx.requested(), "", "{bad:?}: no request may be made");
        assert!(!fx.install_dir.join("mind").exists());
    }
}

#[test]
// spec: STO-89
fn install_sh_refuses_a_latest_release_tag_that_is_not_a_release_tag() {
    let fx = Fixture::new("bad-latest-tag", "1.0.0");
    std::fs::write(
        fx.dir.join("release.json"),
        r#"{"tag_name": "v1.0.0/../../evil"}"#,
    )
    .unwrap();
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);

    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid version"));
    let log = fx.requested();
    assert!(
        !log.contains("/download/"),
        "only the lookup may be requested: {log:?}"
    );
}

#[test]
// spec: STO-89
fn install_sh_accepts_a_prerelease_and_build_version() {
    let fx = Fixture::new("ok-prerelease-version", "1.2.3-rc.1+b5");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    let musl = fx.publish("x86_64-unknown-linux-musl", b"RC");
    fx.publish_sums(&[&musl]);

    let out = run_install_sh_pinned(&fx.bin_dir, &fx.install_dir, "1.2.3-rc.1+b5");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read(fx.install_dir.join("mind")).unwrap(), b"RC");
}

#[test]
// spec: STO-89
fn install_sh_strips_one_leading_v_from_a_pinned_version() {
    let fx = Fixture::new("v-prefixed-version", "1.2.3");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    let musl = fx.publish("x86_64-unknown-linux-musl", b"V");
    fx.publish_sums(&[&musl]);

    let out = run_install_sh_pinned(&fx.bin_dir, &fx.install_dir, "v1.2.3");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read(fx.install_dir.join("mind")).unwrap(), b"V");
    assert!(!fx.requested().contains("/vv1.2.3/"), "{}", fx.requested());

    // Only one: a lone `v` is an empty version, not a latest-release lookup.
    let fx = Fixture::new("lone-v-version", "1.2.3");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_gh_always_fails(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    let out = run_install_sh_pinned(&fx.bin_dir, &fx.install_dir, "v");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid version"));
    assert_eq!(fx.requested(), "");
}

#[test]
// spec: STO-90
fn install_sh_rejects_directory_at_executable_path() {
    let fx = Fixture::new("directory-collision", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    write_fake_gh_always_fails(&fx.bin_dir);
    let asset = fx.publish("x86_64-unknown-linux-musl", b"NEW");
    fx.publish_sums(&[&asset]);
    std::fs::create_dir_all(fx.install_dir.join("mind")).unwrap();
    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("directory"));
    assert!(!fx.install_dir.join("mind/mind").exists());
}

#[test]
// spec: STO-90
fn install_sh_preserves_existing_binary_after_partial_copy_and_replaces_on_success() {
    let fx = Fixture::new("partial-copy", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    write_fake_gh_always_fails(&fx.bin_dir);
    let asset = fx.publish("x86_64-unknown-linux-musl", b"NEW CONTENT");
    fx.publish_sums(&[&asset]);
    std::fs::create_dir_all(&fx.install_dir).unwrap();
    std::fs::write(fx.install_dir.join("mind"), b"WORKING OLD BINARY").unwrap();
    let real_cp = which("cp").unwrap();
    write_exec(
        &fx.bin_dir.join("cp"),
        &format!(
            "#!/bin/sh\ncase \"$2\" in\n*/.mind.*) printf broken > \"$2\"; exit 1 ;;\nesac\nexec {real_cp:?} \"$@\"\n"
        ),
    );
    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(!out.status.success());
    assert_eq!(
        std::fs::read(fx.install_dir.join("mind")).unwrap(),
        b"WORKING OLD BINARY"
    );
    assert_eq!(std::fs::read_dir(&fx.install_dir).unwrap().count(), 1);
    std::fs::remove_file(fx.bin_dir.join("cp")).unwrap();
    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(fx.install_dir.join("mind")).unwrap(),
        b"NEW CONTENT"
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(fx.install_dir.join("mind"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
}

#[test]
// spec: STO-74
fn install_sh_rejects_partial_latest_metadata_transfer() {
    let fx = Fixture::new("partial-metadata", "9.9.9");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_exec(
        &fx.bin_dir.join("curl"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {:?}\nprintf '{{\"tag_name\": \"v9.9.9\"}}\\n'\nexit 18\n",
            fx.log_path
        ),
    );
    let out = run_install_sh(&fx.bin_dir, &fx.install_dir);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("metadata"));
    assert_eq!(fx.requested().lines().count(), 1);
    assert!(!fx.install_dir.exists());
}

#[test]
// spec: STO-52
fn install_sh_terminates_wget_at_wall_clock_deadline() {
    let fx = Fixture::new("wget-deadline", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    // Accelerate only the watchdog's seconds; the fake transfer continues
    // producing bytes throughout them.
    let sleeps = log_sleeps(&fx, "exit 0");
    write_exec(
        &fx.bin_dir.join("wget"),
        "#!/bin/sh\n[ \"$1\" != --version ] || exit 0\nwhile :; do printf x; /bin/sleep 0.02; done\n",
    );
    let out = Command::new(which("sh").unwrap())
        .arg(install_sh_path())
        .env("PATH", &fx.bin_dir)
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("metadata"));
    let sleeps = std::fs::read_to_string(sleeps).unwrap();
    let seconds: Vec<u32> = sleeps.lines().map(|s| s.parse().unwrap()).collect();
    assert_eq!(seconds.iter().sum::<u32>(), 600);
    assert_eq!(seconds.iter().max(), Some(&1));
    assert!(!fx.install_dir.exists());
}

/// Replace the fixture's `sleep` with one that logs the duration asked for and
/// then runs `then`. Returns the log.
fn log_sleeps(fx: &Fixture, then: &str) -> PathBuf {
    let log = fx.dir.join("sleep-args");
    // A link to the real tool, which writing would go through.
    std::fs::remove_file(fx.bin_dir.join("sleep")).unwrap();
    write_exec(
        &fx.bin_dir.join("sleep"),
        &format!("#!/bin/sh\nprintf '%s\\n' \"$1\" >> {log:?}\n{then}\n"),
    );
    log
}

#[test]
// spec: STO-52
fn install_sh_does_not_wait_for_a_watchdog_that_missed_its_stop_signal() {
    // A subshell loses a TERM that arrives before it has reset the traps it
    // was forked with. `kill` here drops every plain TERM, so the watchdog has
    // to see for itself that the download is over.
    let fx = Fixture::new("wget-lost-term", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_wget(&fx.bin_dir, &fx.dir, &fx.log_path);
    let sleeps = log_sleeps(&fx, "exec /bin/sleep 0.05");
    let musl = fx.publish("x86_64-unknown-linux-musl", b"MUSL");
    fx.publish_sums(&[&musl]);

    let out = Command::new(which("sh").unwrap())
        .arg("-c")
        .arg("kill() { case \"$1\" in -*) command kill \"$@\" ;; esac; }; . \"$0\"")
        .arg(install_sh_path())
        .env("PATH", &fx.bin_dir)
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env_remove("MIND_VERSION")
        .locked_output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sleeps = std::fs::read_to_string(sleeps).unwrap();
    assert!(
        sleeps.lines().all(|s| s == "1"),
        "the longest sleep is how long the installer can stall: {sleeps:?}"
    );
}

/// A fixture with a `gh` stub that exits `gh_exit`, run with
/// `MIND_REQUIRE_ATTESTATION` set to `value`.
fn run_strict(tag: &str, gh_exit: i32, value: &str) -> (Fixture, PathBuf, std::process::Output) {
    let fx = Fixture::new(tag, "9.9.9");
    let gh_log = fx.dir.join("gh.log");
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    write_fake_gh_logging(&fx.bin_dir, &gh_log, gh_exit);
    let musl = fx.publish("x86_64-unknown-linux-musl", b"MUSL");
    fx.publish_sums(&[&musl]);
    let out = Command::new("sh")
        .arg(install_sh_path())
        .env(
            "PATH",
            format!(
                "{}:{}",
                fx.bin_dir.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env("MIND_REQUIRE_ATTESTATION", value)
        .env_remove("MIND_VERSION")
        .locked_output()
        .expect("spawn sh resources/install.sh");
    (fx, gh_log, out)
}

#[test]
// spec: STO-92
fn install_sh_pins_the_signer_workflow_when_it_checks_provenance() {
    let (_fx, gh_log, out) = run_strict("strict-ok", 0, "1");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let recorded = std::fs::read_to_string(gh_log).unwrap();
    assert!(
        recorded.contains("--signer-workflow jaemk/mind/.github/workflows/release.yml"),
        "{recorded:?}"
    );
}

#[test]
// spec: STO-92
fn install_sh_required_attestation_stops_a_failed_check_before_install() {
    for value in ["1", "true", "yes"] {
        let (fx, _log, out) = run_strict("strict-fails", 1, value);
        assert!(!out.status.success(), "{value}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("MIND_REQUIRE_ATTESTATION"), "{stderr}");
        assert!(!fx.install_dir.join("mind").exists());
    }
    for value in ["", "0"] {
        let (fx, _log, out) = run_strict("not-strict", 1, value);
        assert!(out.status.success(), "{value:?}");
        assert!(fx.install_dir.join("mind").exists());
    }
}

#[test]
// spec: STO-92
fn install_sh_required_attestation_needs_gh() {
    // A PATH of only the stubs and the tools install.sh needs, so no real `gh`
    // can be found.
    let fx = Fixture::new("strict-no-gh", "9.9.9");
    link_real_tools(&fx.bin_dir, REAL_TOOLS);
    link_real_tools(&fx.bin_dir, &[checksum_tool()]);
    write_fake_uname_linux_x86_64(&fx.bin_dir);
    write_fake_curl(&fx.bin_dir, &fx.dir, &fx.log_path);
    let musl = fx.publish("x86_64-unknown-linux-musl", b"MUSL");
    fx.publish_sums(&[&musl]);
    let out = Command::new(which("sh").unwrap())
        .arg(install_sh_path())
        .env("PATH", &fx.bin_dir)
        .env("MIND_INSTALL_DIR", &fx.install_dir)
        .env("MIND_REQUIRE_ATTESTATION", "1")
        .env_remove("MIND_VERSION")
        .locked_output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("needs gh on PATH"), "{stderr}");
    assert!(!fx.install_dir.join("mind").exists());
}

/// The `targets=(...)` list `resources/publish-release.sh` validates a
/// release's asset set against.
fn publish_release_targets(script: &str) -> BTreeSet<String> {
    let list = script
        .lines()
        .find_map(|l| l.strip_prefix("targets=("))
        .expect("publish-release.sh declares targets=(...)");
    list.trim_end_matches(')')
        .split_whitespace()
        .map(String::from)
        .collect()
}

#[test]
// spec: STO-91
fn publish_release_expects_exactly_the_release_matrix_targets() {
    // A target the matrix builds but the script does not list (or the reverse)
    // fails every release at the asset-set check, after the build.
    let script = std::fs::read_to_string(repo_root().join("resources/publish-release.sh"))
        .expect("read resources/publish-release.sh");
    let yaml = std::fs::read_to_string(release_yml_path()).expect("read release.yml");
    assert_eq!(
        publish_release_targets(&script),
        release_matrix_targets(&yaml)
    );
}

/// A release host for `publish-release.sh`: `git ls-remote` and `gh` stubs over
/// files in one directory (`tag` the commit the tag names, `draft`, `target`,
/// and `notes` of the release, `assets/` its files).
#[cfg(target_os = "linux")]
struct ReleaseHost {
    dir: ScratchDir,
}

#[cfg(target_os = "linux")]
impl ReleaseHost {
    const SHA: &str = "1111111111111111111111111111111111111111";

    fn new(tag: &str) -> ReleaseHost {
        let dir = scratch_dir(tag);
        for sub in ["bin", "staged", "assets", "tmp"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let yaml = std::fs::read_to_string(release_yml_path()).unwrap();
        for target in release_matrix_targets(&yaml) {
            std::fs::write(
                dir.join(format!("staged/mind-9.9.9-{target}.tar.gz")),
                &target,
            )
            .unwrap();
        }
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "## [Unreleased]\n\n## [9.9.9]\n\n- the notes\n",
        )
        .unwrap();
        // The script runs from the repo root and reads its helper from there.
        std::fs::create_dir_all(dir.join("resources")).unwrap();
        std::fs::copy(
            repo_root().join("resources/changelog-section.sh"),
            dir.join("resources/changelog-section.sh"),
        )
        .unwrap();
        write_exec(
            &dir.join("bin/git"),
            "#!/bin/sh\n[ -f tag ] || exit 2\nprintf '%s\\trefs/tags/v9.9.9\\n' \"$(cat tag)\"\n",
        );
        write_exec(
            &dir.join("bin/gh"),
            r#"#!/bin/bash
set -eu
echo "$*" >> calls
verb="$1 $2"
shift 2
files=() target= notes= draft= dir=
while [ $# -gt 0 ]; do
  case "$1" in
    --target) target=$2; shift ;;
    --notes-file) notes=$2; shift ;;
    --dir) dir=$2; shift ;;
    --draft=false) draft=false ;;
    *.tar.gz | */SHA256SUMS) files+=("$1") ;;
  esac
  shift
done
case "$verb" in
  "release view") [ -f draft ] || { echo 'release not found' >&2; exit 1; }; cat draft ;;
  "release create") cp "${files[@]}" assets/; echo true > draft; echo "$target" > target; cp "$notes" notes ;;
  "release upload") cp "${files[@]}" assets/ ;;
  "release download") cp assets/* "$dir"/ ;;
  "release edit")
    [ -z "$target" ] || echo "$target" > target
    [ -z "$notes" ] || cp "$notes" notes
    if [ "$draft" = false ]; then echo false > draft; cp target tag; fi ;;
  "attestation verify") [ ! -f unattested ] ;;
esac
"#,
        );
        ReleaseHost { dir }
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn publish(&self) -> Output {
        Command::new("bash")
            .arg(repo_root().join("resources/publish-release.sh"))
            .args(["staged", "published"])
            .current_dir(&self.dir)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.dir.join("bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("VERSION", "9.9.9")
            .env("GITHUB_SHA", Self::SHA)
            .env("GITHUB_REPOSITORY", "jaemk/mind")
            .env("GH_TOKEN", "none")
            .env("RUNNER_TEMP", self.dir.join("tmp"))
            .locked_output()
            .unwrap()
    }
}

#[test]
#[cfg(target_os = "linux")]
// spec: STO-91
fn publish_release_creates_checks_and_publishes_then_reuses_the_release() {
    let host = ReleaseHost::new("publish-new");
    let out = host.publish();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(host.read("draft").trim(), "false");
    assert_eq!(host.read("tag").trim(), ReleaseHost::SHA);
    assert_eq!(host.read("notes"), "- the notes\n");
    assert_eq!(
        host.read("published/SHA256SUMS"),
        host.read("assets/SHA256SUMS")
    );
    let calls = host.read("calls");
    let at = |needle: &str| calls.find(needle).unwrap_or_else(|| panic!("{calls}"));
    assert!(at("release create") < at("release download"));
    assert!(at("release download") < at("release edit"));

    // A second run changes nothing.
    std::fs::remove_file(host.dir.join("calls")).unwrap();
    assert!(host.publish().status.success());
    let calls = host.read("calls");
    for write in ["release create", "release upload", "release edit"] {
        assert!(!calls.contains(write), "{calls}");
    }
}

#[test]
#[cfg(target_os = "linux")]
// spec: STO-91
fn publish_release_publishes_a_left_over_draft_at_the_selected_commit() {
    let host = ReleaseHost::new("publish-draft");
    host.write("draft", "true\n");
    host.write("target", "2222222222222222222222222222222222222222\n");
    host.write("notes", "- old notes\n");
    let out = host.publish();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(host.read("tag").trim(), ReleaseHost::SHA);
    assert_eq!(host.read("notes"), "- the notes\n");
}

#[test]
#[cfg(target_os = "linux")]
// spec: STO-91
fn publish_release_refuses_an_inconsistent_release() {
    // The tag names another commit.
    let host = ReleaseHost::new("publish-other-tag");
    host.write("tag", "2222222222222222222222222222222222222222\n");
    let out = host.publish();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected 1111"));
    assert_eq!(host.read("calls"), "", "refused before any gh call");

    // A leg is missing from the build.
    let host = ReleaseHost::new("publish-missing-leg");
    std::fs::remove_file(
        host.dir
            .join("staged/mind-9.9.9-aarch64-apple-darwin.tar.gz"),
    )
    .unwrap();
    let out = host.publish();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("inconsistent asset set"));
    assert!(!host.dir.join("draft").exists());

    // A published archive without build provenance.
    let host = ReleaseHost::new("publish-unattested");
    host.write("unattested", "");
    let out = host.publish();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no valid build provenance"));
}

/// `s` with every `sha256 "<hex>"` value blanked.
#[cfg(target_os = "linux")]
fn blank_sha256(s: &str) -> String {
    s.lines()
        .map(|l| match l.trim_start().strip_prefix("sha256 \"") {
            Some(_) => format!("{}sha256 \"-\"", &l[..l.len() - l.trim_start().len()]),
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
#[cfg(target_os = "linux")]
// spec: STO-83
fn update_formula_regenerates_the_committed_formula() {
    // The release workflow overwrites Formula/mind.rb with this script's
    // output, so the two must agree on everything but the checksums: an edit
    // to one alone would be undone, or show up as noise, at the next release.
    let committed =
        std::fs::read_to_string(repo_root().join("Formula/mind.rb")).expect("read Formula/mind.rb");
    let version = committed
        .lines()
        .find_map(|l| l.trim().strip_prefix("version \""))
        .and_then(|v| v.strip_suffix('"'))
        .expect("Formula/mind.rb carries a version line");
    let dir = scratch_dir("formula");
    let dist = dir.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    let yaml = std::fs::read_to_string(release_yml_path()).expect("read release.yml");
    let matrix = release_matrix_targets(&yaml);
    for target in &matrix {
        std::fs::write(dist.join(format!("mind-{version}-{target}.tar.gz")), target).unwrap();
    }
    let out_file = dir.join("mind.rb");
    let out = Command::new("bash")
        .arg(repo_root().join("resources/update-formula.sh"))
        .arg(version)
        .arg(&dist)
        .arg(&out_file)
        .locked_output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let generated = std::fs::read_to_string(&out_file).unwrap();
    assert_eq!(blank_sha256(&generated), blank_sha256(&committed));
    assert!(generated.contains("on_intel"), "{generated}");
    // Every leg the formula pins is an asset the release builds.
    for line in generated.lines() {
        if let Some(url) = line.trim().strip_prefix("url \"") {
            let asset = url.rsplit('/').next().unwrap().trim_end_matches('"');
            let target = asset
                .strip_prefix(&format!("mind-{version}-"))
                .and_then(|t| t.strip_suffix(".tar.gz"))
                .unwrap_or_else(|| panic!("unexpected asset name {asset}"));
            assert!(matrix.contains(target), "{target} is not built");
        }
    }
}

#[test]
// spec: STO-93
fn formula_installs_the_completions_and_man_page_the_binary_generates() {
    let script = std::fs::read_to_string(repo_root().join("resources/update-formula.sh"))
        .expect("read resources/update-formula.sh");
    assert!(
        script.contains(r#"generate_completions_from_executable(bin/"mind", "completions")"#),
        "the formula must install the completion scripts"
    );
    assert!(
        script.contains(r#"(man1/"mind.1").write Utils.safe_popen_read(bin/"mind", "man")"#),
        "the formula must install the man page"
    );
    // Homebrew runs these in its install sandbox: an empty home and a
    // scrubbed environment. `generate_completions_from_executable` passes each
    // of its default shells as the last argument.
    let home = scratch_dir("brew-home");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(args)
            .env_clear()
            .env("HOME", &*home)
            .locked_output()
            .unwrap()
    };
    for shell in ["bash", "zsh", "fish"] {
        let out = run(&["completions", shell]);
        assert!(
            out.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("mind"),
            "{shell} completions are empty"
        );
    }
    let man = run(&["man"]);
    assert!(
        man.status.success(),
        "{}",
        String::from_utf8_lossy(&man.stderr)
    );
    assert!(
        String::from_utf8_lossy(&man.stdout).contains(".TH mind 1"),
        "mind man must print the mind(1) page"
    );
    let left: Vec<_> = std::fs::read_dir(&home).unwrap().collect();
    assert!(left.is_empty(), "wrote to the home: {left:?}");
}

#[test]
fn changelog_section_prints_only_the_named_version() {
    let dir = scratch_dir("changelog");
    let file = dir.join("CHANGELOG.md");
    std::fs::write(
        &file,
        "# Changelog\n\n## [Unreleased]\n\n## [1.2.10]\n\n- ten\n\n## [1.2.1] - 2026-01-01\n\n\
         ### Fixed\n\n- one\n\n## [1.2.0]\n\n- zero\n",
    )
    .unwrap();
    let run = |version: &str| {
        Command::new("bash")
            .arg(repo_root().join("resources/changelog-section.sh"))
            .arg(version)
            .arg(&file)
            .locked_output()
            .unwrap()
    };
    let one = run("1.2.1");
    assert!(one.status.success());
    assert_eq!(String::from_utf8_lossy(&one.stdout), "### Fixed\n\n- one\n");
    // `1.2.1` is not a prefix match for `1.2.10`.
    let ten = run("1.2.10");
    assert_eq!(String::from_utf8_lossy(&ten.stdout), "- ten\n");
    let missing = run("1.3.0");
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
}

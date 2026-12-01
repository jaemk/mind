//! Ignored files (spec/ignore.md, IGN-1..21): which paths under an item are
//! excluded from the store copy and from the content hash.
//!
//! An item's path names a directory whose whole tree is copied at install and
//! walked to compute the drift hash (LIFE-15). That is fine while the directory
//! holds only the item, and wrong the moment an item's path IS the repo root,
//! which a source declares to ship a top-level `SKILL.md`: `.git/` lands in the
//! store and the item reads as drifted after every commit in the source clone.
//!
//! The rule this module enforces is one rule shared by both walks: what is not
//! installed is not hashed (IGN-10). Hashing a file that is not installed makes
//! `upgrade` offer changes the user cannot see; installing a file that is not
//! hashed makes a change to it invisible to drift detection.
//!
//! Ignores are source truth (declared in `mind.toml`), never local config, so
//! an item's hash is a property of the source rather than of the machine that
//! computed it.

use std::path::Path;

use crate::error::{MindError, Result};

/// Version-control metadata directories, excluded from every item's copy and
/// hash whether or not the source declares anything (IGN-2).
///
/// This is the whole of the built-in set. Build and dependency output
/// (`target/`, `node_modules/`, `__pycache__/`) is deliberately NOT implied:
/// mind cannot tell a build directory from a directory a skill ships on
/// purpose, and guessing would silently drop a file the author meant to
/// install. A source that wants those excluded lists them.
pub const BUILTIN_IGNORES: [&str; 4] = [".git", ".hg", ".svn", ".bzr"];

/// One compiled ignore entry.
#[derive(Debug, Clone)]
struct Rule {
    pattern: glob::Pattern,
    /// A trailing `/` in the entry: matches a directory (and its subtree) only,
    /// never a file of the same name (IGN-3).
    dir_only: bool,
}

/// The compiled ignore set for one item: the built-ins plus whatever the source
/// declared for it (IGN-1).
///
/// `#[derive(Default)]` gives the EMPTY set: zero rules, not even the
/// built-ins. That is deliberate and distinct from [`IgnoreSet::builtin()`]
/// (the built-ins with no source declaration, IGN-2) and from
/// [`IgnoreSet::new`] (a source declaration plus the built-ins): `default()`
/// exists for a caller that has not yet resolved any ignore list at all (e.g.
/// hashing a path with no item context), not as a shorthand for "no
/// declaration".
#[derive(Debug, Clone, Default)]
pub struct IgnoreSet {
    rules: Vec<Rule>,
}

impl IgnoreSet {
    /// Compile `entries` (already resolved to this item's effective list) into a
    /// matcher, validating each as a safe relative pattern (IGN-4).
    ///
    /// `item` names the item the entries belong to, for the error message.
    pub fn new(entries: &[String], item: &str) -> Result<Self> {
        let mut rules = Vec::new();
        for raw in entries {
            let entry = raw.trim();
            // spec: IGN-4 -- a pattern is a safe relative path (the DSC-71..73
            // rule): an absolute or `~`-rooted entry, a `..` component, or a NUL
            // is a hard error rather than a silently inert entry, since an entry
            // that never matches reads at a glance like one that does.
            if entry.is_empty() {
                return Err(bad_ignore(item, raw, "it is empty"));
            }
            if entry.contains('\0') {
                return Err(bad_ignore(item, raw, "it contains a NUL byte"));
            }
            if entry.starts_with('/') || entry.starts_with('~') {
                return Err(bad_ignore(
                    item,
                    raw,
                    "it is not relative; an ignore pattern is matched against paths \
                     inside the item, so it must not start with '/' or '~'",
                ));
            }
            // spec: IGN-6 -- gitignore reads a leading `!` as "re-include";
            // the glob crate reads it as a literal character, so `!keep.log`
            // would match only a file named `!keep.log` and the file meant to
            // be kept would stay excluded by the broader entry.
            if entry.starts_with('!') {
                return Err(bad_ignore(
                    item,
                    raw,
                    "it starts with '!', but ignore patterns have no negation; \
                     narrow the other entries so they do not match the file instead",
                ));
            }
            let dir_only = entry.ends_with('/');
            // spec: IGN-4 -- `is_ignored` matches against a path rendered from
            // `Path::components()`, which never yields an empty or `.`
            // component. A pattern that keeps one in its own text (`./scratch/`,
            // `a/./b`, `a//b`, `scratch/.`) can never match anything: it reads
            // like the path it spells but is silently inert, exactly what IGN-4
            // exists to prevent. Drop those components instead of accepting a
            // pattern that can never fire.
            let body = entry
                .split('/')
                .filter(|c| !c.is_empty() && *c != ".")
                .collect::<Vec<_>>()
                .join("/");
            if body.is_empty() {
                return Err(bad_ignore(
                    item,
                    raw,
                    "it names only the item root after removing '.' and empty components",
                ));
            }
            if body.split('/').any(|c| c == "..") {
                return Err(bad_ignore(
                    item,
                    raw,
                    "it has a '..' component, which would reach outside the item",
                ));
            }
            let pattern = glob::Pattern::new(&body)
                .map_err(|e| bad_ignore(item, raw, &format!("it is not a valid glob ({e})")))?;
            rules.push(Rule { pattern, dir_only });
        }
        // The built-ins are appended last and are never user-supplied, so they
        // cannot fail to compile.
        //
        // spec: IGN-2 IGN-21 -- `dir_only: false`, matching a FILE of the same
        // name too, not only a directory: `.git` is a regular FILE in a
        // submodule, a `git worktree` checkout, and `git init
        // --separate-git-dir`, exactly the trees IGN-21 names as this
        // feature's reach. Matching only a directory would leave a dangling
        // `.git` pointer FILE in the store copy, which is what this whole
        // built-in set exists to prevent.
        for name in BUILTIN_IGNORES {
            rules.push(Rule {
                pattern: glob::Pattern::new(name).expect("built-in ignore is a valid glob"),
                dir_only: false,
            });
        }
        Ok(IgnoreSet { rules })
    }

    /// The built-ins alone: the set every item has with no declaration (IGN-2).
    pub fn builtin() -> Self {
        IgnoreSet::new(&[], "").expect("built-in-only set always compiles")
    }

    /// Whether `rel` (a path relative to the item root, `/`-separated) is
    /// excluded. `is_dir` selects whether a directory-only rule can match.
    ///
    /// A matching directory is not descended into by the callers, so its whole
    /// subtree is skipped without being walked (IGN-3).
    pub fn is_ignored(&self, rel: &Path, is_dir: bool) -> bool {
        // Compare on a `/`-joined rendering so a pattern reads the same on every
        // platform, matching how the patterns are written in `mind.toml`.
        let rel: String = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if rel.is_empty() {
            return false;
        }
        // spec: IGN-3 -- `require_literal_separator` makes `*` stop at a `/`
        // and `**` cross it, which is what a path pattern is expected to mean.
        // The crate's DEFAULT is the opposite (a bare `*` spans separators), so
        // this is not the same matching the item selectors use: those match a
        // flat item name, where the question never arises.
        let opts = glob::MatchOptions {
            require_literal_separator: true,
            ..glob::MatchOptions::new()
        };
        self.rules.iter().any(|r| {
            if r.dir_only && !is_dir {
                return false;
            }
            r.pattern.matches_with(&rel, opts)
        })
    }

    /// Whether any ancestor directory of `rel` is ignored, which makes `rel`
    /// itself ignored.
    ///
    /// The tree walks skip an ignored directory outright and never look inside
    /// it, so they do not need this. It is for the callers that hold a file path
    /// directly (the `expand:` conflict check, IGN-12, and the file-list filters
    /// of IGN-11) and must reach the same verdict the walk would.
    pub fn is_under_ignored(&self, rel: &Path) -> bool {
        let mut prefix = std::path::PathBuf::new();
        let mut comps: Vec<_> = rel.components().collect();
        // The final component is the file itself; ancestors are everything before.
        comps.pop();
        for c in comps {
            prefix.push(c);
            if self.is_ignored(&prefix, true) {
                return true;
            }
        }
        self.is_ignored(rel, false)
    }
}

fn bad_ignore(item: &str, entry: &str, reason: &str) -> MindError {
    // spec: DSC-95 -- the entry is raw `mind.toml` text, so it is sanitized
    // before being composed into the message.
    MindError::BadIgnorePattern {
        item: crate::sanitize::strip_ansi(item),
        entry: crate::sanitize::strip_ansi(entry),
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn set(entries: &[&str]) -> IgnoreSet {
        IgnoreSet::new(
            &entries.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "skill:t",
        )
        .expect("compiles")
    }

    /// The built-in set applies with no declaration at all, and matches a
    /// directory OR a file of the same name: `.git` is a regular FILE (not a
    /// directory) in a submodule, a `git worktree` checkout, and `git init
    /// --separate-git-dir`, so the built-in set must catch that shape too, not
    /// only the ordinary top-level-clone directory shape.
    // spec: IGN-2 IGN-21
    #[test]
    fn builtin_vcs_dirs_are_ignored_without_any_declaration() {
        let s = IgnoreSet::builtin();
        for name in BUILTIN_IGNORES {
            assert!(
                s.is_ignored(&PathBuf::from(name), true),
                "{name} must be ignored as a directory"
            );
            assert!(
                s.is_ignored(&PathBuf::from(name), false),
                "{name} must be ignored as a FILE too (a submodule/worktree/\
                 separate-git-dir `.git` is a file, not a directory)"
            );
        }
        // Build output is deliberately not implied.
        assert!(!s.is_ignored(&PathBuf::from("target"), true));
        assert!(!s.is_ignored(&PathBuf::from("node_modules"), true));
    }

    /// A trailing `/` restricts a rule to directories; without it either matches.
    // spec: IGN-3
    #[test]
    fn trailing_slash_marks_a_directory_only_rule() {
        let dir_only = set(&["scratch/"]);
        assert!(dir_only.is_ignored(&PathBuf::from("scratch"), true));
        assert!(
            !dir_only.is_ignored(&PathBuf::from("scratch"), false),
            "a file named `scratch` is not what `scratch/` names"
        );
        let either = set(&["scratch"]);
        assert!(either.is_ignored(&PathBuf::from("scratch"), true));
        assert!(either.is_ignored(&PathBuf::from("scratch"), false));
    }

    /// `*` does not cross a separator; `**` does.
    // spec: IGN-3
    #[test]
    fn glob_semantics_match_the_item_selectors() {
        let s = set(&["*.tmp", "docs/**"]);
        assert!(s.is_ignored(&PathBuf::from("a.tmp"), false));
        assert!(
            !s.is_ignored(&PathBuf::from("sub/a.tmp"), false),
            "`*` must not cross a `/`"
        );
        assert!(s.is_ignored(&PathBuf::from("docs/guide/x.md"), false));
    }

    /// The IGN-3 consequences as written: a no-slash entry anchors at the item
    /// root, `**/name/` reaches every depth (the root included), and `foo/**`
    /// matches the contents but not `foo` itself.
    // spec: IGN-3
    #[test]
    fn documented_anchoring_and_double_star_consequences_hold() {
        let s = set(&["target"]);
        assert!(s.is_ignored(&PathBuf::from("target"), true));
        assert!(!s.is_ignored(&PathBuf::from("sub/target"), true));

        let any = set(&["**/target/"]);
        assert!(any.is_ignored(&PathBuf::from("target"), true));
        assert!(any.is_ignored(&PathBuf::from("sub/target"), true));
        assert!(any.is_ignored(&PathBuf::from("a/b/target"), true));
        assert!(!any.is_ignored(&PathBuf::from("a/b/target"), false));

        let contents = set(&["foo/**"]);
        assert!(!contents.is_ignored(&PathBuf::from("foo"), true));
        assert!(contents.is_ignored(&PathBuf::from("foo/a.md"), false));
        assert!(contents.is_ignored(&PathBuf::from("foo/x/a.md"), false));
    }

    /// A gitignore-style negation is refused rather than compiled into a
    /// pattern that matches only a file literally named `!...`, which would
    /// leave the file the author meant to keep excluded by the broader entry.
    // spec: IGN-6
    #[test]
    fn a_leading_bang_negation_is_refused() {
        for bad in ["!keep.log", " !keep.log", "!docs/"] {
            let err = IgnoreSet::new(&["*.log".to_string(), bad.to_string()], "skill:t")
                .expect_err(&format!("{bad:?} must be refused"));
            assert!(
                err.to_string().contains("negation"),
                "{bad:?} must name negation, got {err}"
            );
        }
        // A `!` that does not start the entry is an ordinary character.
        let s = set(&["sub/!keep", "a!b"]);
        assert!(s.is_ignored(&PathBuf::from("sub/!keep"), false));
        assert!(s.is_ignored(&PathBuf::from("a!b"), false));
    }

    /// An ancestor match makes a nested file ignored, which is how the
    /// file-list filters reach the same verdict the tree walk does.
    // spec: IGN-11
    #[test]
    fn a_file_under_an_ignored_directory_is_ignored() {
        let s = set(&["scratch/"]);
        assert!(s.is_under_ignored(&PathBuf::from("scratch/notes/a.md")));
        assert!(!s.is_under_ignored(&PathBuf::from("keep/a.md")));
        // The built-ins participate too.
        assert!(IgnoreSet::builtin().is_under_ignored(&PathBuf::from(".git/config")));
    }

    /// Unsafe and malformed patterns are refused at compile, not left inert.
    // spec: IGN-4
    #[test]
    fn unsafe_or_malformed_patterns_are_refused() {
        for bad in [
            "",
            "  ",
            "/etc/passwd",
            "~/secrets",
            "../outside",
            "a/../b",
            "[bad",
        ] {
            let err = IgnoreSet::new(&[bad.to_string()], "skill:t")
                .expect_err(&format!("{bad:?} must be refused"));
            assert!(
                matches!(err, MindError::BadIgnorePattern { .. }),
                "{bad:?} must be a BadIgnorePattern, got {err}"
            );
        }
        // A `..` that is only part of a NAME is fine.
        assert!(IgnoreSet::new(&["a..b".to_string()], "skill:t").is_ok());
    }

    /// The root itself is never ignored, whatever the rules say: an item is not
    /// its own exclusion.
    // spec: IGN-5
    #[test]
    fn the_item_root_is_never_ignored() {
        let s = set(&["*"]);
        assert!(!s.is_ignored(&PathBuf::from(""), true));
        // Control: the same pattern set does ignore anything below the root.
        assert!(s.is_ignored(&PathBuf::from("notes.md"), false));
    }

    /// A leading `./` is normalized away rather than left in the compiled
    /// pattern: `is_ignored` drops a `CurDir` component when rendering the
    /// real path it matches against, so a pattern that keeps "./" in its own
    /// text can never match anything -- it reads like `scratch/` but is
    /// silently inert.
    // spec: IGN-4
    #[test]
    fn a_leading_cur_dir_component_is_normalized_not_left_inert() {
        let s = set(&["./scratch/"]);
        assert!(
            s.is_ignored(&PathBuf::from("scratch"), true),
            "`./scratch/` must behave exactly like `scratch/`, not match nothing"
        );
        let s2 = set(&["././nested/file.md"]);
        assert!(
            s2.is_ignored(&PathBuf::from("nested/file.md"), false),
            "repeated leading './' components must all be stripped"
        );
    }

    /// Interior `.` and empty components are normalized the same way: the
    /// path being matched never carries one, so a pattern that kept one could
    /// never fire.
    // spec: IGN-4
    #[test]
    fn interior_cur_dir_and_empty_components_are_normalized() {
        let s = set(&["a/./b", "c//d", "scratch/.", "e/.//./f/"]);
        assert!(s.is_ignored(&PathBuf::from("a/b"), false));
        assert!(s.is_ignored(&PathBuf::from("c/d"), false));
        assert!(s.is_ignored(&PathBuf::from("scratch"), true));
        assert!(s.is_ignored(&PathBuf::from("e/f"), true));
        assert!(
            !s.is_ignored(&PathBuf::from("e/f"), false),
            "the trailing `/` still marks a directory-only rule"
        );
    }

    /// An entry that names only the item root (`.`, `./`, `.//.`) can never
    /// match (the root is never ignored, IGN-5), so it is refused rather than
    /// compiled into an inert rule.
    // spec: IGN-4
    #[test]
    fn an_entry_naming_only_the_root_is_refused() {
        for bad in [".", "./", ".//.", "././"] {
            let err = IgnoreSet::new(&[bad.to_string()], "skill:t")
                .expect_err(&format!("{bad:?} must be refused"));
            assert!(
                matches!(err, MindError::BadIgnorePattern { .. }),
                "{bad:?} must be a BadIgnorePattern, got {err}"
            );
        }
    }
}

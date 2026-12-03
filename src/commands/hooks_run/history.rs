//! The hook run history: filters, log display, and JSON.

use super::*;

/// `mind hooks history --json`'s result document (CLI-253).
#[derive(Serialize, Debug)]
pub(super) struct HooksHistoryResult {
    pub(super) schema: u8,
    pub(super) action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<String>,
    pub(super) records: Vec<HistoryRecordJson>,
}

/// One `hooks history --json` record: the HOOK-160 object, plus the saved
/// output under `--show` (HOOK-169).
#[derive(Serialize, Debug)]
pub(super) struct HistoryRecordJson {
    #[serde(flatten)]
    pub(super) record: HookRecord,
    /// The log's text; `null` when the record names a log that is gone.
    /// Absent without `--show` or when no log was saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output: Option<Option<String>>,
}

/// What `mind hooks history` was asked for (CLI-253, CLI-254, HOOK-169).
#[derive(Debug, Default)]
pub struct HistoryQuery {
    pub target: Option<String>,
    pub failed: bool,
    pub outcomes: Vec<Outcome>,
    pub events: Vec<String>,
    pub since: Option<String>,
    pub limit: Option<usize>,
    pub show: bool,
}

impl HistoryQuery {
    /// Whether anything narrows the history beyond its own contents.
    fn filters(&self) -> bool {
        self.target.is_some()
            || self.failed
            || !self.outcomes.is_empty()
            || !self.events.is_empty()
            || self.since.is_some()
            // `--limit 0` empties a non-empty history, so it counts too.
            || self.limit == Some(0)
    }
}

/// `mind hooks history [target] [filters] [--limit N] [--show]` -- show recent
/// hook results from the history file, oldest first (HOOK-167).
// spec: HOOK-167 HOOK-169 CLI-253 CLI-254
pub fn history(paths: &Paths, q: &HistoryQuery) -> Result<()> {
    let path = crate::hook::log::history_file(&paths.mind_home);
    let all = crate::hook::log::read_history(&path).map_err(|e| MindError::io(&path, e))?;
    let filter = q
        .target
        .as_deref()
        .map(|t| history_target(t, &all))
        .transpose()?;
    let since = q.since.as_deref().map(since_cutoff).transpose()?;
    // `--failed` is shorthand for `--outcome failed`; given both, either matches.
    let mut outcomes = q.outcomes.clone();
    if q.failed {
        outcomes.push(Outcome::Failed);
    }
    let mut records: Vec<HookRecord> = all
        .into_iter()
        .filter(|r| outcomes.is_empty() || outcomes.contains(&r.outcome))
        .filter(|r| q.events.is_empty() || q.events.contains(&r.event))
        .filter(|r| since.as_deref().is_none_or(|s| r.at.as_str() >= s))
        .filter(|r| filter.as_ref().is_none_or(|f| record_matches(r, f)))
        .collect();
    if let Some(n) = q.limit {
        let drop = records.len().saturating_sub(n);
        records.drain(..drop);
    }

    let cap = paths
        .settings()
        .config()
        .ok()
        .and_then(|c| c.hook_history)
        .unwrap_or(crate::hook::log::DEFAULT_HISTORY);
    // spec: HOOK-164 -- say the history is off even when an older file still
    // holds records, so they are not read as current. Under `--json` the note
    // goes to stderr, outside the document.
    if cap == 0 {
        crate::render::note(
            "note: hook history is off (hook-history = 0 in config.toml); \
             nothing new is recorded",
        );
    }

    if crate::render::ctx().json {
        return emit_json(&HooksHistoryResult {
            schema: 1,
            action: "hooks-history",
            target: q.target.clone(),
            records: records
                .into_iter()
                .map(|r| HistoryRecordJson {
                    output: (q.show && r.log.is_some()).then(|| read_log(&r)),
                    record: r,
                })
                .collect(),
        });
    }

    if records.is_empty() {
        if cap > 0 && q.filters() {
            println!("no recorded hook results match");
        } else if cap > 0 {
            println!("no hook results recorded");
        }
        return Ok(());
    }
    for r in &records {
        println!("{}", history_line(r));
        let Some(log) = &r.log else {
            continue;
        };
        if !q.show {
            println!("    log: {log}");
            continue;
        }
        // spec: HOOK-169 -- the log itself, verbatim (it is already tagged
        // and headed), or a note that it is gone.
        match std::fs::File::open(log) {
            Ok(file) => {
                println!("    log: {log}");
                print_log(file);
            }
            Err(_) => println!("    log: {log} (no longer on disk)"),
        }
    }
    Ok(())
}

/// The text of `r`'s saved log, sanitized line by line (DSC-95: it is the
/// hook's own output), or `None` when it cannot be read.
pub(super) fn read_log(r: &HookRecord) -> Option<String> {
    let file = std::fs::File::open(r.log.as_deref()?).ok()?;
    let mut text = String::new();
    for_each_log_line(file, |l| {
        text.push_str(l);
        text.push('\n');
        true
    });
    Some(text)
}

/// The longest line [`for_each_log_line`] reads at once: a log's own lines are
/// at most 64 KiB plus a tag (HOOK-165), so only a file that is not a hook log
/// is ever cut here.
pub(super) const SHOW_LINE_MAX: u64 = 128 * 1024;

/// Call `f` with each line of a saved log, sanitized (DSC-95) one line at a
/// time: `strip_ansi` folds a newline into a space, so the file is split
/// first, and a large log is never held in memory whole (HOOK-169). A read
/// error ends the lines where it happened.
pub(super) fn for_each_log_line(file: std::fs::File, mut f: impl FnMut(&str) -> bool) {
    use std::io::{BufRead, Read};
    let mut reader = std::io::BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader
            .by_ref()
            .take(SHOW_LINE_MAX)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if !f(&strip_ansi(&String::from_utf8_lossy(&line))) {
            break;
        }
    }
}

/// Print a saved log under `--show` (HOOK-169), streamed.
pub(super) fn print_log(file: std::fs::File) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for_each_log_line(file, |l| writeln!(out, "{l}").is_ok());
}

/// The earliest `at` a `--since` value keeps (CLI-254), as an RFC 3339 prefix
/// that compares as text against the records' `at`: a duration counts back
/// from now; a date or time is taken as UTC.
pub(super) fn since_cutoff(value: &str) -> Result<String> {
    let v = value.trim();
    if let Ok(secs) = crate::auto_update::parse_duration(v) {
        let now = crate::auto_update::now();
        return Ok(crate::hook::log::rfc3339(now.saturating_sub(secs)));
    }
    let bad = || MindError::BadHistorySince {
        value: value.to_string(),
    };
    // YYYY-MM-DD, then optionally THH:MM, :SS, and a trailing Z.
    let body = v.strip_suffix('Z').unwrap_or(v);
    let shape_ok = |s: &str, pattern: &str| {
        s.len() == pattern.len()
            && s.bytes().zip(pattern.bytes()).all(|(c, p)| match p {
                b'9' => c.is_ascii_digit(),
                _ => c == p,
            })
    };
    let ok = ["9999-99-99", "9999-99-99T99:99", "9999-99-99T99:99:99"]
        .iter()
        .any(|p| shape_ok(body, p));
    if !ok {
        return Err(bad());
    }
    // The fields in range too, so a typo is refused rather than silently
    // matching nothing (or everything). Offsets per the patterns above.
    let field = |at: usize| body.get(at..at + 2).and_then(|s| s.parse::<u32>().ok());
    let in_range = |at: usize, lo: u32, hi: u32| field(at).is_none_or(|n| (lo..=hi).contains(&n));
    if !(in_range(5, 1, 12)
        && in_range(8, 1, 31)
        && in_range(11, 0, 23)
        && in_range(14, 0, 59)
        && in_range(17, 0, 59))
    {
        return Err(bad());
    }
    Ok(body.to_string())
}

/// One `hooks history` text line: when, outcome, event, target, label, and
/// status, plus the verb that ran it. An item hook's label is its event
/// (HOOK-160), already in the line, so only a source hook's label is shown.
pub(super) fn history_line(r: &HookRecord) -> String {
    let (target, label) = match &r.item {
        Some(item) => (format!("{}#{item}", r.source), String::new()),
        None => (r.source.clone(), format!(" '{}'", r.label)),
    };
    let status = if r.outcome.ran() {
        format!(" ({})", r.status_text())
    } else {
        String::new()
    };
    let commit = r
        .commit
        .as_deref()
        .map(|c| format!(" at {}", short_commit(c)))
        .unwrap_or_default();
    // The outcome column fits the longest outcome, `interrupted`.
    format!(
        "{}  {:<11} {:<9} {target}{label}{status}{commit}  [{}]",
        r.at,
        r.outcome.as_str(),
        r.event,
        r.verb
    )
}

pub(super) fn short_commit(c: &str) -> &str {
    c.get(..12).unwrap_or(c)
}

/// Read a `hooks history` target the way [`resolve_hook_target`] reads a
/// `hooks run`/`hooks list` one, against the recorded identities instead of
/// the registry (CLI-253): a `source:` prefix forces the source reading, and
/// a target equal to a recorded source identity is that source even when it
/// carries `#` (an item-link instance, LNK-4). Anything else falls back to
/// the `#`-split heuristic.
// spec: CLI-253 HOOK-105
pub(super) fn history_target(target: &str, records: &[HookRecord]) -> Result<HookTarget> {
    let trimmed = target.trim();
    if let Some(rest) = trimmed.strip_prefix("source:") {
        return Ok(HookTarget::Source(rest.trim().to_string()));
    }
    if records.iter().any(|r| r.source == trimmed) {
        return Ok(HookTarget::Source(trimmed.to_string()));
    }
    parse_hook_target(trimmed)
}

/// Whether a history record belongs to a `hooks history` target: a source
/// filter matches the record's source (an item hook of a matched source
/// included); an item ref matches only that item's hooks.
pub(super) fn record_matches(r: &HookRecord, target: &HookTarget) -> bool {
    match target {
        HookTarget::Source(selector) => source_matches_glob(&r.source, selector),
        HookTarget::Item(item_ref) => {
            let Some(item) = r.item.as_deref() else {
                return false;
            };
            let Some((kind, name)) = item.split_once(':') else {
                return false;
            };
            item_ref
                .source
                .as_deref()
                .is_none_or(|s| source_matches_glob(&r.source, s))
                && item_ref.kind.is_none_or(|k| k.as_str() == kind)
                && name_matches(name, &item_ref.name)
        }
    }
}

pub(super) fn name_matches(name: &str, pattern: &str) -> bool {
    if crate::resolve::is_glob(pattern) {
        glob::Pattern::new(pattern).is_ok_and(|p| p.matches(name))
    } else {
        name == pattern
    }
}

/// The newest history record for one hook, for `hooks list` (HOOK-168):
/// matched on source, item, event, and command, where the command is the one
/// that ran or one it replaced (a consumer's override, HOOK-56).
pub(super) fn last_result<'a>(
    history: &'a [HookRecord],
    source: &str,
    item: Option<&str>,
    event: &str,
    command: &str,
) -> Option<&'a HookRecord> {
    let source = strip_ansi(source);
    let command = strip_ansi(command);
    history.iter().rev().find(|r| {
        r.source == source
            && r.item.as_deref() == item
            && r.event == event
            && (r.command == command || r.replaced.contains(&command))
    })
}

/// The `hooks list` text for a hook's last result (HOOK-168), naming the
/// command that ran when it was an override of `command`.
pub(super) fn last_result_text(r: &HookRecord, command: &str) -> String {
    let mut s = format!("last: {} ", r.outcome.as_str());
    if r.outcome.ran() {
        s.push_str(&format!("({}) ", r.status_text()));
    }
    s.push_str(&r.at);
    if r.command != strip_ansi(command) {
        s.push_str(&format!(", ran in its place: {}", r.command));
    }
    if let Some(log) = &r.log {
        s.push_str(&format!(", log: {log}"));
    }
    s
}

/// The history for `hooks list`, empty when it cannot be read.
pub(super) fn load_history(paths: &Paths) -> Vec<HookRecord> {
    crate::hook::log::read_history(&crate::hook::log::history_file(&paths.mind_home))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

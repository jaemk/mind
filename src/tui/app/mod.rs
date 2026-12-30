//! App state model for the interactive TUI.
//!
//! Pure state; no I/O, no ratatui. All state transitions are through methods so
//! the logic is unit-testable without a terminal.

use crate::commands::LearnTarget;
use crate::kind::ItemKind;
use crate::tui::data::Snapshot;
use crate::tui::event::Intent;
use crate::tui::tree::{TreeNode, flatten_tree, is_auto_expanded};

mod actions;
mod dialog;

/// A pending mutating action waiting for confirmation.
// spec: TUI-24
#[derive(Debug, Clone)]
pub struct PendingAction {
    pub kind: ActionKind,
    /// Human-readable description shown in the confirm dialog.
    pub description: String,
    /// The dependency tree to show in the confirm modal (DEP-40). Only set for a
    /// Learn action whose closure adds dependencies beyond the explicit
    /// selection; `None` for every other action and for a Learn that pulls in
    /// nothing extra (the confirm stays as before in that case).
    // spec: DEP-40
    pub dep_tree: Option<String>,
    /// For `ActionKind::Upgrade` only: the exact item keys (`kind:name`) the
    /// confirm modal listed and the user consented to, computed by
    /// `initiate_upgrade`'s authoritative (memo-bypassing) recompute. The apply
    /// is scoped to exactly this set (`commands::UpgradeOpts::keys`), so the
    /// applied set equals the confirmed set BY CONSTRUCTION rather than by two
    /// independent computations happening to agree (TUI-72, TUI-73). Unused
    /// (left empty) for every other action kind.
    // spec: TUI-72 TUI-73
    pub upgrade_keys: Vec<String>,
}

impl PendingAction {
    /// Construct a pending action with no dependency tree and no upgrade-key
    /// scope (the common case for every non-Learn, non-Upgrade action, for a
    /// Learn that adds no dependencies, and for any Upgrade built directly
    /// rather than through `initiate_upgrade`, e.g. in tests).
    pub fn new(kind: ActionKind, description: String) -> Self {
        PendingAction {
            kind,
            description,
            dep_tree: None,
            upgrade_keys: Vec::new(),
        }
    }
}

/// Detail lines for an item dialog (TUI-26): kind and source always, the commit
/// when installed, a status line when the installed item is out of date
/// (TUI-63, M2 -- mirrors the CLI's CLI-75 `(outdated; run mind upgrade)`
/// note), and the description (if any) after a blank separator line.
fn item_detail(
    kind: ItemKind,
    source: &str,
    commit: Option<&str>,
    stale: bool,
    description: Option<&str>,
) -> Vec<String> {
    let mut d = vec![
        format!("kind:   {}", kind.as_str()),
        format!("source: {source}"),
    ];
    if let Some(c) = commit.filter(|c| !c.is_empty()) {
        d.push(format!("commit: {}", c.chars().take(8).collect::<String>()));
    }
    if stale {
        // spec: TUI-63
        d.push("status: out of date (run upgrade)".to_string());
    }
    if let Some(s) = description {
        d.push(String::new());
        d.push(s.to_string());
    }
    d
}

/// What kind of action is being confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionKind {
    /// Install the available item of `source` with exactly this key (TUI-20).
    Learn { item_key: String, source: String },
    /// Install several available items at once (TUI-20).
    LearnMany { targets: Vec<LearnTarget> },
    /// Uninstall the installed item with exactly this key (TUI-20).
    Forget { item_key: String },
    /// Uninstall every item installed from a source (TUI-26).
    ForgetSource { source: String },
    /// Delete the unmanaged item with exactly this key (UNM-6).
    ForgetUnmanaged { item_key: String },
    /// Meld a source (TUI-21) with the full `meld` flag set (TUI-77). Used when
    /// the user submits the meld input or confirms a preview meld.
    Meld { args: Box<crate::cli::MeldArgs> },
    /// Enable a declared profile of a melded source (`learn <source>
    /// --profile <name>`, TUI-78, PROF-17).
    EnableProfile { source: String, profile: String },
    /// Disable an enabled profile of a melded source (`forget <source>
    /// --profile <name>`, TUI-78, PROF-25).
    DisableProfile { source: String, profile: String },
    /// Install every enabled profile's members that are not installed
    /// (`learn <source> --profile <each>`, TUI-79, PROF-17).
    InstallProfiles {
        source: String,
        profiles: Vec<String>,
    },
    /// Re-run an install ([`ActionKind::can_force`]) with
    /// `--force` after it stopped on a link target mind did not create
    /// (TUI-80), or when the user confirmed it with `f` up front (TUI-82).
    Forced(Box<ActionKind>),
    /// Unmeld a source (TUI-21).
    Unmeld { name: String, forget: bool },
    /// Sync all sources (TUI-22).
    Sync,
    /// Upgrade pending items (TUI-22).
    Upgrade,
    /// Add an agent home (lobe) via `config lobes add` (TUI-23, CLI-112).
    // spec: TUI-23
    LobeAdd { path: String },
    /// Remove an agent home (lobe) via `config lobes remove` (TUI-23, CLI-113).
    // spec: TUI-23
    LobeRemove { path: String },
    /// Set (or clear) the namespace alias for a source (TUI-53, NS-30).
    /// Selected from the source details dialog when no items are installed.
    /// Does not go through the confirm modal: `activate_dialog` intercepts this
    /// and opens the namespace-input overlay instead.
    // spec: TUI-53
    SetNamespace { source: String },
}

impl ActionKind {
    /// Whether a link conflict stopping this action can be retried with
    /// `--force` (TUI-80): the installs, not yet forced.
    pub fn can_force(&self) -> bool {
        matches!(
            self,
            ActionKind::Learn { .. }
                | ActionKind::LearnMany { .. }
                | ActionKind::EnableProfile { .. }
                | ActionKind::InstallProfiles { .. }
        )
    }

    /// Whether it installs items named by themselves rather than by a profile,
    /// so its confirm shows their dependencies (DEP-40).
    pub fn is_learn(&self) -> bool {
        matches!(
            self,
            ActionKind::Learn { .. } | ActionKind::LearnMany { .. }
        )
    }

    /// Whether it removes items and nothing else.
    fn is_forget(&self) -> bool {
        matches!(
            self,
            ActionKind::Forget { .. }
                | ActionKind::ForgetSource { .. }
                | ActionKind::ForgetUnmanaged { .. }
        )
    }

    /// A Meld of `spec` with no flags.
    #[cfg(test)]
    pub fn meld(spec: impl Into<String>) -> Self {
        ActionKind::Meld {
            args: Box::new(crate::cli::MeldArgs {
                repo: Some(spec.into()),
                ..Default::default()
            }),
        }
    }
}

/// The `meld` input line parsed with the CLI's own `meld` arguments (TUI-77),
/// so every flag `mind meld` takes works here with the same meaning and
/// validation. No binary name and no global flags: `--yes` or `--json` in the
/// line is an unknown argument.
#[derive(Debug, clap::Parser)]
#[command(
    name = "meld",
    no_binary_name = true,
    disable_help_flag = true,
    disable_version_flag = true
)]
struct MeldLine {
    #[command(flatten)]
    args: crate::cli::MeldArgs,
}

/// Parse the meld input: a repo spec, then any `meld` flags (TUI-77). Words
/// split on whitespace (no quoting: a spec, ref, or profile name never holds a
/// space). A clap error is reduced to its first line; a line with flags but no
/// repo spec is refused, since the TUI has no current directory to default to.
// spec: TUI-77
pub fn parse_meld_line(line: &str) -> std::result::Result<crate::cli::MeldArgs, String> {
    use clap::{CommandFactory as _, Parser as _};
    let words: Vec<&str> = line.split_whitespace().collect();
    let parsed = MeldLine::try_parse_from(words).map_err(|e| {
        let text = e.to_string();
        let first = text.lines().next().unwrap_or_default();
        let first = first.strip_prefix("error: ").unwrap_or(first);
        // spec: CLI-281
        match crate::cli::removed::replacement(&e, &MeldLine::command()) {
            Some(usage) => format!("{first}; use '{usage}' instead"),
            None => first.to_string(),
        }
    })?;
    if parsed.args.repo.is_none() {
        return Err("enter a repo spec before the flags".to_string());
    }
    Ok(parsed.args)
}

/// The status-bar text for a failed action (TUI-84): the error, plus, when a
/// hook failed or was interrupted, where its result and output are kept, since
/// the hook's own output went past on a terminal the TUI has since redrawn.
// spec: TUI-84
pub fn action_error_text(error: &crate::error::MindError) -> String {
    match error {
        crate::error::MindError::HookFailed { .. }
        | crate::error::MindError::HookInterrupted { .. } => {
            format!("{error}\nsee `mind hooks history --limit 1 --show` for the hook's result")
        }
        _ => format!("{error}"),
    }
}

/// A details-and-actions dialog, opened with Enter on a source or item (TUI-26).
/// It describes the focused node and offers the actions valid for it; choosing
/// one runs it through the normal confirm-and-execute path (TUI-24).
#[derive(Debug, Clone)]
pub struct Dialog {
    /// The node being acted on (its name).
    pub title: String,
    /// Detail lines describing the node.
    pub detail: Vec<String>,
    /// Offered actions, in order.
    pub actions: Vec<DialogAction>,
    /// Index of the highlighted action.
    pub selected: usize,
}

/// A profile change whose preview the event loop computes before the confirm
/// modal is drawn (TUI-78).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePreviewRequest {
    pub source: String,
    /// The profile to enable or disable, or every enabled profile for an
    /// Install-enabled action (TUI-79).
    pub profiles: Vec<String>,
    /// True to install (enable), false to disable.
    pub enable: bool,
}

/// An action that can be executed for a given node: the kind and the prompt.
/// Constructed by `App::node_actions`, the single place where prompt strings
/// live.
#[derive(Debug, Clone)]
pub struct ItemAction {
    pub kind: ActionKind,
    pub description: String,
}

/// One selectable action in a details dialog (TUI-26): an `ItemAction` plus a
/// menu label.
#[derive(Debug, Clone)]
pub struct DialogAction {
    /// Menu label shown to the user.
    pub label: String,
    /// The action run when chosen.
    pub kind: ActionKind,
    /// The confirm-modal description for the chosen action.
    pub description: String,
}

impl DialogAction {
    fn from_item_action(label: String, a: ItemAction) -> Self {
        DialogAction {
            label,
            kind: a.kind,
            description: a.description,
        }
    }
}

/// The complete UI state.
// spec: TUI-10 TUI-11 TUI-14
pub struct App {
    // --- filters / search ---
    pub search: String,
    pub kind_filter: Option<ItemKind>,
    pub source_filter: Option<String>,

    // --- tree state ---
    /// Nodes from the last snapshot, filtered/flattened for display.
    pub visible: Vec<FlatNode>,
    /// Selected row index into `visible`.
    pub selected: usize,
    /// Expanded node IDs (for non-auto-expanded nodes: InstalledItem,
    /// AvailableItem, SuggestedSource).
    pub expanded: std::collections::HashSet<String>,
    /// Collapsed auto-expanded node IDs (for Source and KindBucket nodes).
    /// Auto-expanded nodes are shown by default; inserting an ID here hides
    /// their children until explicitly re-expanded.
    // spec: TUI-11
    pub collapsed: std::collections::HashSet<String>,
    /// The last snapshot we applied.
    pub last_snapshot: Option<Snapshot>,

    // --- groups ---
    pub installed_collapsed: bool,
    pub available_collapsed: bool,

    // --- modal state ---
    pub pending_action: Option<PendingAction>,
    pub modal_visible: bool,
    /// The open details-and-actions dialog (Enter on a source/item, TUI-26).
    // spec: TUI-26
    pub dialog: Option<Dialog>,
    /// Cached first-visible-row offset for the tree list, kept so the highlight
    /// stays within the middle two-thirds of the viewport (TUI-16). Updated by
    /// the render pass, which knows the actual viewport height.
    // spec: TUI-16
    pub scroll: std::cell::Cell<usize>,
    /// Tree rows the last draw had room for, so the poll knows which rows are
    /// on screen (TUI-87). Updated by the render pass alongside `scroll`.
    pub view_rows: std::cell::Cell<usize>,

    // --- status ---
    pub status: Option<String>,
    pub error: Option<String>,
    /// What the last refresh failed with, `None` once one works again.
    // spec: TUI-97
    pub refresh_error: Option<String>,

    // --- spec-input / preview state (TUI-30, TUI-31) ---
    /// True when the user is entering a repo spec via the `m` key flow.
    pub spec_input_active: bool,
    /// The text being typed into the spec input box.
    pub spec_input_text: String,
    /// Set by expand of a SuggestedSource; the event loop consumes this to call preview().
    // spec: TUI-31
    pub pending_preview: Option<crate::cli::MeldArgs>,
    /// The pending action was confirmed; the event loop runs it after a draw.
    // spec: TUI-92
    pub confirmed: bool,
    /// Set when an install is armed; the event loop consumes this to compute
    /// the dependency tree (I/O) and stash it onto the pending action so the
    /// confirm modal can show it (DEP-40).
    // spec: DEP-40
    pub pending_learn_preview: bool,
    /// Set by `activate_dialog` for a profile change; the event loop consumes
    /// it to compute what the change installs or forgets (I/O) and appends
    /// that to the pending action's confirm description (TUI-78).
    // spec: TUI-78
    pub pending_profile_preview: Option<ProfilePreviewRequest>,

    // --- lobe management state (TUI-23) ---
    /// True when the lobes management modal is open (list + add/remove).
    // spec: TUI-23
    pub lobes_modal_visible: bool,
    /// Configured lobes shown in the lobes modal; mirrors last snapshot.
    pub lobes: Vec<String>,
    /// The managed policy's lobes, shown above `lobes` and never selected.
    // spec: TUI-90
    pub policy_lobes: Vec<String>,
    /// The managed policy fixes the lobes: none can be added or removed.
    // spec: TUI-90
    pub lobes_locked: bool,
    /// Selected row in the lobes modal list.
    pub lobes_selected: usize,
    /// True when the user is typing a new lobe path in the add-lobe input box.
    pub lobe_input_active: bool,
    /// Text being typed into the add-lobe input box.
    pub lobe_input_text: String,

    // --- namespace input state (TUI-53) ---
    /// True when the namespace-input overlay is open for editing a source's alias.
    // spec: TUI-53
    pub namespace_input_active: bool,
    /// Text being typed into the namespace-input box (the new alias).
    // spec: TUI-53
    pub namespace_input_text: String,
    /// Source whose namespace alias is being edited.
    // spec: TUI-53
    pub namespace_input_source: Option<String>,

    // --- misc ---
    pub mutating: bool,
    /// Bumped each time a snapshot other than a poll result is applied (an
    /// action's own reload), so a poll begun before it is dropped (TUI-86).
    // spec: TUI-86
    pub snapshot_epoch: u64,
    pub quit: bool,
    pub search_focused: bool,
    /// True after one Ctrl-C: a second consecutive Ctrl-C force-exits from any
    /// mode (TUI-43). Any other key disarms it.
    pub ctrl_c_armed: bool,
    /// True after one Esc pressed in normal mode (not search-focused) while a
    /// settled search filter is active: a second consecutive Esc then clears
    /// the filter (TUI-69). Any other intent disarms it, so Esc does not wipe
    /// a filter the user set moments ago just because they pressed Esc to
    /// dismiss something else in between.
    // spec: TUI-69
    pub search_clear_armed: bool,
    /// True when the `?` keymap help overlay is open (TUI-64). Toggled by `?`
    /// in normal mode; any key closes it while open (mod.rs intercepts before
    /// normal-mode routing, mirroring the lobes-modal pattern).
    // spec: TUI-64
    pub help_visible: bool,
}

/// One row in the flat (display) tree.
#[derive(Debug, Clone)]
pub struct FlatNode {
    pub id: String,
    pub label: String,
    pub depth: usize,
    pub expandable: bool,
    pub expanded: bool,
    pub node: TreeNode,
}

impl App {
    /// Create a new App, seeded from CLI arguments (TUI-2).
    // spec: TUI-2
    pub fn new(
        seed_query: String,
        seed_kind: Option<ItemKind>,
        seed_source: Option<String>,
    ) -> Self {
        App {
            search: seed_query,
            kind_filter: seed_kind,
            source_filter: seed_source,
            visible: Vec::new(),
            selected: 0,
            expanded: std::collections::HashSet::new(),
            collapsed: std::collections::HashSet::new(),
            last_snapshot: None,
            installed_collapsed: false,
            available_collapsed: false,
            pending_action: None,
            modal_visible: false,
            dialog: None,
            scroll: std::cell::Cell::new(0),
            view_rows: std::cell::Cell::new(0),
            status: None,
            error: None,
            refresh_error: None,
            spec_input_active: false,
            spec_input_text: String::new(),
            pending_preview: None,
            confirmed: false,
            pending_learn_preview: false,
            pending_profile_preview: None,
            lobes_modal_visible: false,
            lobes: Vec::new(),
            policy_lobes: Vec::new(),
            lobes_locked: false,
            lobes_selected: 0,
            lobe_input_active: false,
            lobe_input_text: String::new(),
            namespace_input_active: false,
            namespace_input_text: String::new(),
            namespace_input_source: None,
            mutating: false,
            snapshot_epoch: 0,
            quit: false,
            search_focused: false,
            ctrl_c_armed: false,
            help_visible: false,
            search_clear_armed: false,
        }
    }

    /// Apply a data snapshot, rebuilding the tree. Preserves selection and
    /// expansion state across refreshes (TUI-15). Also refreshes the lobes
    /// list for the lobes modal (TUI-23).
    // spec: TUI-15 TUI-86
    pub fn apply_snapshot(&mut self, snapshot: Snapshot) {
        self.snapshot_epoch += 1;
        self.store_snapshot(snapshot);
    }

    fn store_snapshot(&mut self, snapshot: Snapshot) {
        // Any successful snapshot-applying refresh ends a mutation: clearing the
        // flag here is what re-arms the once-a-second poll after a successful
        // learn/forget/sync/upgrade/meld/lobe action (TUI-15). The mid-action
        // assertion in `take_pending_action` still holds because the flag is set
        // and observed before any snapshot is applied.
        // spec: TUI-15
        self.mutating = false;
        // Refresh lobes from snapshot before storing (TUI-23).
        // spec: TUI-23
        self.lobes = snapshot.lobes.clone();
        self.policy_lobes = snapshot.policy_lobes.clone();
        self.lobes_locked = snapshot.lobes_locked;
        // Clamp selection in case lobes list shrank.
        self.lobes_selected = self.lobes_selected.min(self.lobes.len().saturating_sub(1));
        // spec: TUI-95
        if !snapshot.recovered.is_empty() {
            self.set_status(snapshot.recovered.join("\n"));
        }
        self.last_snapshot = Some(snapshot);
        self.rebuild_tree();
    }

    /// The melded sources with a row in the last drawn viewport, plus the
    /// selected row's source (TUI-87). A dependency row belongs to the source
    /// of the item it sits under (DEP-2 keeps edges within a source).
    // spec: TUI-87
    pub fn sources_on_screen(&self) -> std::collections::HashSet<String> {
        let start = self.scroll.get().min(self.visible.len());
        let end = (start + self.view_rows.get()).min(self.visible.len());
        let mut out: std::collections::HashSet<String> = (start..end)
            .filter_map(|i| self.row_source(i))
            .map(str::to_string)
            .collect();
        if self.selected < self.visible.len()
            && let Some(s) = self.row_source(self.selected)
        {
            out.insert(s.to_string());
        }
        out
    }

    /// The source the row at `idx` belongs to. A dependency row takes that of
    /// the nearest row above it that has one.
    fn row_source(&self, idx: usize) -> Option<&str> {
        self.visible
            .get(..=idx)?
            .iter()
            .rev()
            .find_map(|n| match &n.node {
                TreeNode::DepChild(_) => None,
                TreeNode::Source(s) => Some(Some(s.name.as_str())),
                TreeNode::KindBucket { source, .. } => Some(Some(source.as_str())),
                TreeNode::InstalledItem(i) => Some(Some(i.source.as_str())),
                TreeNode::AvailableItem(a) => Some(Some(a.source.as_str())),
                _ => Some(None),
            })?
    }

    /// Apply a snapshot only if the data changed (used for poll ticks). A poll
    /// result does not bump `snapshot_epoch`: only an out-of-band reload
    /// invalidates polls already in flight (TUI-86).
    ///
    /// The comparison is by VALUE: a poll that observes identical state is a
    /// no-op, so the tree is not rebuilt and the redraw shows the same frame.
    /// (This gate previously compared a `generation` counter that `data::load`
    /// minted fresh on every call, so it never matched and every tick rebuilt.)
    // spec: TUI-15
    pub fn apply_snapshot_if_changed(&mut self, snapshot: Snapshot) {
        if self.last_snapshot.as_ref() != Some(&snapshot) {
            self.store_snapshot(snapshot);
        }
    }

    /// Rebuild the flat visible list from the current snapshot and filters,
    /// preserving the selected item by ID if possible.
    fn rebuild_tree(&mut self) {
        let Some(snap) = &self.last_snapshot else {
            return;
        };

        // Remember what was selected by ID so we can restore after rebuild.
        let selected_id = self.visible.get(self.selected).map(|n| n.id.clone());

        // spec: TUI-88 -- dependency subtrees are built only where expanded.
        let nodes = crate::tui::tree::build_tree_expanded(
            snap,
            &self.search,
            self.kind_filter,
            self.source_filter.as_deref(),
            (self.installed_collapsed, self.available_collapsed),
            &self.expanded,
        );
        self.visible = flatten_tree(&nodes, &self.expanded, &self.collapsed);

        // Restore selection to same ID, or clamp.
        if let Some(id) = selected_id {
            if let Some(idx) = self.visible.iter().position(|n| n.id == id) {
                self.selected = idx;
            } else {
                self.selected = self.selected.min(self.visible.len().saturating_sub(1));
            }
        } else {
            self.selected = self.selected.min(self.visible.len().saturating_sub(1));
        }
    }

    // --- Intent handling ---

    /// Apply a non-action intent (movement, expand/collapse, search, etc.).
    // spec: TUI-11 TUI-14
    pub fn apply_intent(&mut self, intent: Intent) {
        // spec: TUI-69 - any intent OTHER than SearchClear disarms the
        // two-step settled-filter clear, so an unrelated Esc (or any other
        // key) in between does not leave a stale arm primed for a LATER Esc
        // to consume.
        if !matches!(intent, Intent::SearchClear) {
            self.search_clear_armed = false;
        }
        match intent {
            Intent::MoveUp
            | Intent::MoveDown
            | Intent::PageUp
            | Intent::PageDown
            | Intent::Expand
            | Intent::Collapse
            | Intent::ToggleExpand => self.apply_navigation_intent(intent),
            Intent::OpenDialog => {
                self.open_dialog();
            }
            Intent::JumpToSearch => {
                self.search_focused = true;
            }
            Intent::SearchChar(_)
            | Intent::SearchBackspace
            | Intent::SearchClear
            | Intent::SearchSubmit => self.apply_search_intent(intent),
            Intent::ActionLearn => {
                self.initiate_learn();
            }
            Intent::ActionForget => {
                self.initiate_forget();
            }
            Intent::ActionSync => {
                self.initiate_sync();
            }
            Intent::ActionUpgrade => {
                self.initiate_upgrade();
            }
            Intent::ActionMeld => {
                self.initiate_meld();
            }
            Intent::ActionUnmeld => {
                self.initiate_unmeld();
            }
            Intent::CancelAction => self.cancel_action(),
            Intent::SpecInputChar(_)
            | Intent::SpecInputBackspace
            | Intent::PreviewReady { .. }
            | Intent::PreviewError { .. } => self.apply_spec_intent(intent),
            // spec: TUI-64 - toggle the `?` keymap help overlay.
            Intent::ToggleHelp => {
                self.help_visible = !self.help_visible;
            }
            Intent::ActionLobes
            | Intent::ActionLobeAdd
            | Intent::ActionLobeRemove
            | Intent::LobeInputChar(_)
            | Intent::LobeInputBackspace
            | Intent::NamespaceInputChar(_)
            | Intent::NamespaceInputBackspace
            | Intent::LobeSelectUp
            | Intent::LobeSelectDown => self.apply_lobe_intent(intent),
            Intent::Quit => {
                self.quit = true;
            }
            _ => {}
        }
    }

    /// Movement and expand/collapse intents.
    // spec: TUI-11 TUI-31
    fn apply_navigation_intent(&mut self, intent: Intent) {
        match intent {
            Intent::MoveUp => {
                self.error = None;
                self.status = None;
                if self.selected > 0 {
                    self.selected -= 1;
                }
            }
            Intent::MoveDown => {
                self.error = None;
                self.status = None;
                if self.selected + 1 < self.visible.len() {
                    self.selected += 1;
                }
            }
            Intent::PageUp => {
                self.error = None;
                self.status = None;
                let page = self.page_size();
                self.selected = self.selected.saturating_sub(page);
            }
            Intent::PageDown => {
                self.error = None;
                self.status = None;
                let page = self.page_size();
                self.selected = (self.selected + page).min(self.visible.len().saturating_sub(1));
            }
            Intent::Expand => {
                if let Some(node) = self.visible.get(self.selected).cloned() {
                    if let TreeNode::SuggestedSource(ref sug) = node.node {
                        self.request_preview(sug);
                    } else if self.set_expanded(&node, Some(true)) {
                        self.rebuild_tree();
                    }
                }
            }
            Intent::Collapse => {
                if let Some(node) = self.visible.get(self.selected).cloned() {
                    if self.set_expanded(&node, Some(false)) {
                        self.rebuild_tree();
                    } else if node.depth > 0
                        && !is_auto_expanded(&node.node)
                        && !self.expanded.contains(&node.id)
                    {
                        // Jump to parent for already-collapsed non-auto leaves.
                        // spec: TUI-11
                        let parent_depth = node.depth - 1;
                        if let Some(idx) = (0..self.selected)
                            .rev()
                            .find(|&i| self.visible[i].depth == parent_depth)
                        {
                            self.selected = idx;
                        }
                    }
                }
            }
            Intent::ToggleExpand => {
                if let Some(node) = self.visible.get(self.selected).cloned() {
                    if let TreeNode::SuggestedSource(ref sug) = node.node {
                        self.request_preview(sug);
                    } else if self.set_expanded(&node, None) {
                        self.rebuild_tree();
                    } else if !is_auto_expanded(&node.node) {
                        // Non-expandable non-auto node: still rebuild so the tree
                        // reflects any state changes (no-op in practice).
                        self.rebuild_tree();
                    }
                }
            }
            _ => {}
        }
    }

    /// Search-box intents (TUI-14, TUI-69).
    fn apply_search_intent(&mut self, intent: Intent) {
        match intent {
            Intent::SearchChar(c) => {
                if self.search_focused {
                    self.search.push(c);
                    self.rebuild_tree();
                }
            }
            Intent::SearchBackspace => {
                if self.search_focused {
                    self.search.pop();
                    self.rebuild_tree();
                }
            }
            // spec: TUI-69 - Esc while actively typing in the search box (or
            // with no filter at all) still clears/unfocuses immediately: only
            // a SETTLED filter (non-empty, not focused -- i.e. Tab/Enter was
            // already used to submit it) gets the two-step confirm, so a
            // reflexive Esc elsewhere in normal mode does not wipe a filter
            // the user deliberately kept in effect.
            Intent::SearchClear => {
                if self.search_focused || self.search.is_empty() {
                    self.search.clear();
                    self.search_focused = false;
                    self.search_clear_armed = false;
                    self.rebuild_tree();
                } else if self.search_clear_armed {
                    self.search.clear();
                    self.search_clear_armed = false;
                    self.rebuild_tree();
                } else {
                    self.search_clear_armed = true;
                    self.set_status("Press Esc again to clear the search filter.".to_string());
                }
            }
            Intent::SearchSubmit => {
                self.search_focused = false;
            }
            _ => {}
        }
    }

    /// Cancel whichever input mode or modal is open, else the pending action.
    fn cancel_action(&mut self) {
        if self.namespace_input_active {
            // Esc while in namespace-input mode cancels the input (TUI-53).
            // spec: TUI-53
            self.namespace_input_active = false;
            self.namespace_input_source = None;
            self.namespace_input_text.clear();
        } else if self.lobe_input_active {
            // Esc while in lobe-input mode cancels the input.
            self.lobe_input_active = false;
            self.lobe_input_text.clear();
            self.lobes_modal_visible = true; // return to lobes list
        } else if self.spec_input_active {
            // Esc while in spec-input mode cancels the input.
            self.spec_input_active = false;
            self.spec_input_text.clear();
            self.status = None;
            self.error = None;
        } else if self.lobes_modal_visible {
            // Esc/n closes the lobes modal.
            self.lobes_modal_visible = false;
        } else {
            // Cancel a pending confirm modal (decline preview meld too).
            self.pending_action = None;
            self.modal_visible = false;
            // Drop any queued learn-preview request: declining installs
            // nothing (DEP-41), so the closure tree is never fetched.
            // spec: DEP-41
            self.pending_learn_preview = false;
        }
    }

    /// Spec-input and meld-preview intents (TUI-30, TUI-77).
    fn apply_spec_intent(&mut self, intent: Intent) {
        match intent {
            // spec: TUI-30
            // Editing clears a TUI-77 parse error, so it never describes a
            // line the user has since changed.
            Intent::SpecInputChar(c) => {
                if self.spec_input_active {
                    self.spec_input_text.push(c);
                    self.error = None;
                }
            }
            Intent::SpecInputBackspace => {
                if self.spec_input_active {
                    self.spec_input_text.pop();
                    self.error = None;
                }
            }
            // Enter in the spec-input box is handled by the event loop
            // (`handle_spec_input_key`), which needs I/O.
            // Set a preview result (called by the event loop after preview() succeeds).
            // This creates a Meld PendingAction and shows the confirm modal.
            // spec: TUI-31
            Intent::PreviewReady { meld, name, items } => {
                self.spec_input_active = false;
                let mut desc = match items.len() {
                    0 => format!("Meld {name}? It offers no items."),
                    1 => format!("Meld {name}? It offers 1 item:\n"),
                    n => format!("Meld {name}? It offers {n} items:\n"),
                };
                for item in &items {
                    desc.push_str("\n  ");
                    desc.push_str(item);
                }
                self.pending_action =
                    Some(PendingAction::new(ActionKind::Meld { args: meld }, desc));
                self.modal_visible = true;
                self.status = None;
                self.error = None;
            }
            // spec: TUI-31
            Intent::PreviewError { message } => {
                self.spec_input_active = false;
                self.spec_input_text.clear();
                self.set_error(message);
            }
            _ => {}
        }
    }

    /// Lobe-management and namespace-input intents (TUI-23, TUI-53).
    fn apply_lobe_intent(&mut self, intent: Intent) {
        match intent {
            // --- Lobe management intents (TUI-23) ---

            // spec: TUI-23 CLI-111
            Intent::ActionLobes => {
                self.lobes_modal_visible = true;
                self.lobe_input_active = false;
                self.lobe_input_text.clear();
                // Clamp selection.
                self.lobes_selected = self.lobes_selected.min(self.lobes.len().saturating_sub(1));
            }
            // spec: TUI-23 TUI-90 CLI-112
            Intent::ActionLobeAdd => {
                if self.lobes_modal_visible && !self.lobes_locked {
                    self.lobe_input_active = true;
                    self.lobe_input_text.clear();
                }
            }
            // spec: TUI-23 CLI-113
            Intent::ActionLobeRemove => {
                if self.lobes_modal_visible && !self.lobes.is_empty() {
                    let path = self.lobes[self.lobes_selected].clone();
                    let desc = format!("Remove agent home (lobe) \"{}\"?", path);
                    self.pending_action =
                        Some(PendingAction::new(ActionKind::LobeRemove { path }, desc));
                    self.lobes_modal_visible = false;
                    self.modal_visible = true;
                }
            }
            Intent::LobeInputChar(c) => {
                if self.lobe_input_active {
                    self.lobe_input_text.push(c);
                }
            }
            Intent::LobeInputBackspace => {
                if self.lobe_input_active {
                    self.lobe_input_text.pop();
                }
            }
            // Enter in the lobe-path box is handled by the event loop
            // (`handle_lobe_input_key`), which dispatches the action.
            // Namespace-input intents (TUI-53): route text into the namespace-input box.
            // spec: TUI-53
            Intent::NamespaceInputChar(c) => {
                if self.namespace_input_active {
                    self.namespace_input_text.push(c);
                }
            }
            Intent::NamespaceInputBackspace => {
                if self.namespace_input_active {
                    self.namespace_input_text.pop();
                }
            }
            Intent::LobeSelectUp => {
                if self.lobes_selected > 0 {
                    self.lobes_selected -= 1;
                }
            }
            Intent::LobeSelectDown if self.lobes_selected + 1 < self.lobes.len() => {
                self.lobes_selected += 1;
            }
            _ => {}
        }
    }

    /// The rows a page key moves: what the last draw showed.
    fn page_size(&self) -> usize {
        self.view_rows.get().max(1)
    }

    /// Ask the event loop for what a suggested source offers.
    // spec: TUI-31
    fn request_preview(&mut self, suggestion: &crate::tui::tree::SuggestedSourceInfo) {
        self.pending_preview = Some(suggestion.meld.clone());
        self.set_status(format!("Previewing {}...", suggestion.name));
    }

    /// Empty the text field being typed into, keeping it open.
    // spec: TUI-93
    pub fn clear_input(&mut self) {
        if self.namespace_input_active {
            self.namespace_input_text.clear();
        } else if self.lobe_input_active {
            self.lobe_input_text.clear();
        } else if self.spec_input_active {
            self.spec_input_text.clear();
            self.error = None;
        } else if self.search_focused {
            self.search.clear();
            self.rebuild_tree();
        }
    }

    /// The user confirmed the pending action: close the confirm and hand the
    /// action to the event loop, which runs it once the screen says so.
    // spec: TUI-92
    pub fn confirm_pending(&mut self) {
        self.confirmed = true;
        self.modal_visible = false;
        self.set_status("Working...".to_string());
    }

    /// Set the expansion state for `node`.  `want = None` toggles;
    /// `Some(true)` expands; `Some(false)` collapses.  Returns `true` when
    /// `rebuild_tree` should be called afterward.
    ///
    /// Does NOT handle the SuggestedSource preview trigger (side effect kept in
    /// the caller) or the Collapse parent-jump fallback (position-sensitive,
    /// kept in the Collapse intent arm).
    // spec: TUI-11
    fn set_expanded(&mut self, node: &FlatNode, want: Option<bool>) -> bool {
        if is_auto_expanded(&node.node) {
            match node.node {
                TreeNode::InstalledGroup => {
                    let expand = want.unwrap_or(self.installed_collapsed);
                    self.installed_collapsed = !expand;
                }
                TreeNode::AvailableGroup => {
                    let expand = want.unwrap_or(self.available_collapsed);
                    self.available_collapsed = !expand;
                }
                _ => {
                    let currently = !self.collapsed.contains(&node.id);
                    let expand = want.unwrap_or(!currently);
                    if expand {
                        self.collapsed.remove(&node.id);
                    } else {
                        self.collapsed.insert(node.id.clone());
                    }
                }
            }
            true
        } else {
            let currently = self.expanded.contains(&node.id);
            let expand = want.unwrap_or(!currently);
            if expand {
                if !currently && node.expandable {
                    self.expanded.insert(node.id.clone());
                    true
                } else {
                    false
                }
            } else if self.expanded.remove(&node.id) {
                true
            } else {
                false // was already collapsed; Collapse arm handles parent-jump
            }
        }
    }

    /// An install stopped on a link target mind did not create (`path`):
    /// offer the same install again with `--force` behind a fresh confirm
    /// (TUI-80). Anything else, or an already-forced retry, is a plain error.
    // spec: TUI-80
    pub fn offer_force_retry(&mut self, kind: ActionKind, error: &crate::error::MindError) {
        // The action has finished, so the poll resumes (TUI-15) whether or not
        // a retry is offered: `set_error` clears this too, but the retry path
        // below does not reach it, and a declined retry would otherwise leave
        // the poll off for the rest of the session.
        self.mutating = false;
        let crate::error::MindError::LinkOccupied { path, .. } = error else {
            self.set_error(action_error_text(error));
            return;
        };
        if !kind.can_force() {
            self.set_error(action_error_text(error));
            return;
        }
        let shown = crate::sanitize::strip_ansi(path);
        self.pending_action = Some(PendingAction::new(
            ActionKind::Forced(Box::new(kind)),
            format!(
                "{shown} is in the way: mind did not create it.\n\nRetry with --force, \
                 replacing it and any other link target in the way?"
            ),
        ));
        self.modal_visible = true;
    }

    /// The user confirmed the pending install with `f` (TUI-82): run it with
    /// `--force`, so every link target in the way is replaced without a
    /// conflict stop. False (the pending action unchanged) when it is not a
    /// forceable install.
    // spec: TUI-82
    pub fn force_pending_action(&mut self) -> bool {
        let Some(action) = self.pending_action.as_mut() else {
            return false;
        };
        if !action.kind.can_force() {
            return false;
        }
        let inner = std::mem::replace(&mut action.kind, ActionKind::Sync);
        action.kind = ActionKind::Forced(Box::new(inner));
        true
    }

    /// Take the pending action (consume it for execution).
    pub fn take_pending_action(&mut self) -> Option<PendingAction> {
        let action = self.pending_action.take();
        if action.is_some() {
            self.modal_visible = false;
            self.mutating = true;
        }
        action
    }

    pub fn is_mutating(&self) -> bool {
        self.mutating
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn set_status(&mut self, s: String) {
        self.status = Some(s);
        self.error = None;
    }

    /// A refresh failed. It is shown when it is new, or when there is nothing
    /// else to show, so that one that goes on failing hides no other message.
    // spec: TUI-97
    pub fn refresh_failed(&mut self, message: String) {
        let known = self.refresh_error.as_ref() == Some(&message);
        if !known || (self.error.is_none() && self.status.is_none()) {
            self.error = Some(message.clone());
            self.status = None;
        }
        self.refresh_error = Some(message);
    }

    /// A refresh worked: what an earlier one failed with is not true any more.
    // spec: TUI-97
    pub fn refresh_worked(&mut self) {
        if self
            .refresh_error
            .take()
            .is_some_and(|e| self.error == Some(e))
        {
            self.error = None;
        }
    }

    pub fn set_error(&mut self, s: String) {
        self.error = Some(s);
        self.status = None;
        self.mutating = false;
    }
}

#[cfg(test)]
mod tests;

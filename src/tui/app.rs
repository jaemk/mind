//! App state model for the interactive TUI.
//!
//! Pure state; no I/O, no ratatui. All state transitions are through methods so
//! the logic is unit-testable without a terminal.

use crate::kind::ItemKind;
use crate::tui::data::Snapshot;
use crate::tui::event::Intent;
use crate::tui::preview::SourcePreview;
use crate::tui::tree::{TreeNode, flatten_tree, is_auto_expanded};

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

/// Build the source-qualified learn ref the TUI/CLI use for an Available item:
/// `{source}#{item_key}` when a source is recorded, else the bare `item_key`.
/// This mirrors the qualification `action::execute` applies for `ActionKind::Learn`
/// so the previewed tree (DEP-40) matches what confirming installs (DEP-41).
// spec: DEP-40
pub fn learn_ref(item_key: &str, source: &str) -> String {
    if source.is_empty() {
        item_key.to_string()
    } else {
        format!("{source}#{item_key}")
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
    if let Some(c) = commit {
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
    /// Install an available item (TUI-20).
    Learn { item_key: String, source: String },
    /// Uninstall an installed item (TUI-20).
    Forget { item_key: String },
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
    /// Re-run an install (`Learn`, `EnableProfile`, `InstallProfiles`) with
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
                | ActionKind::EnableProfile { .. }
                | ActionKind::InstallProfiles { .. }
        )
    }

    /// A Meld of `spec` with no flags: what confirming a preview meld runs
    /// (TUI-31).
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
    use clap::Parser as _;
    let words: Vec<&str> = line.split_whitespace().collect();
    let parsed = MeldLine::try_parse_from(words).map_err(|e| {
        let text = e.to_string();
        let first = text.lines().next().unwrap_or_default();
        first.strip_prefix("error: ").unwrap_or(first).to_string()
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

/// An action that can be executed for a given node: the kind, description, and
/// (for Learn) the dependency-closure preview ref.  Constructed by
/// `App::node_actions`; the single place where prompt strings and learn-ref
/// qualification live.
#[derive(Debug, Clone)]
pub struct ItemAction {
    pub kind: ActionKind,
    pub description: String,
    /// Source-qualified ref for the closure preview (DEP-40); None except for Learn.
    pub learn_ref: Option<String>,
}

/// One selectable action in a details dialog (TUI-26).  Wraps an `ItemAction`
/// (which owns the kind/description/learn_ref) plus a menu label.
#[derive(Debug, Clone)]
pub struct DialogAction {
    /// Menu label shown to the user.
    pub label: String,
    /// The action run when chosen.
    pub kind: ActionKind,
    /// The confirm-modal description for the chosen action.
    pub description: String,
    /// For an Install action, the learn-ref whose dependency closure the event
    /// loop previews (DEP-40); None for every other action.
    pub learn_ref: Option<String>,
}

impl DialogAction {
    fn from_item_action(label: String, a: ItemAction) -> Self {
        DialogAction {
            label,
            kind: a.kind,
            description: a.description,
            learn_ref: a.learn_ref,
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

    // --- spec-input / preview state (TUI-30) ---
    /// True when the user is entering a repo spec via the `m` key flow.
    pub spec_input_active: bool,
    /// The text being typed into the spec input box.
    pub spec_input_text: String,
    /// An active preview (shallow clone awaiting confirm/decline). Dropping this
    /// field discards the temp clone (via SourcePreview::drop, TUI-30).
    pub active_preview: Option<SourcePreview>,
    /// Set by expand of a SuggestedSource; the event loop consumes this to call preview().
    pub pending_preview_spec: Option<String>,
    /// Set by `initiate_learn`; the event loop consumes this to call
    /// `commands::learn_preview` (I/O) and stash the resulting dependency tree
    /// onto the pending Learn action so the confirm modal can show it (DEP-40).
    // spec: DEP-40
    pub pending_learn_ref: Option<String>,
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
    pub size: (u16, u16),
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
            spec_input_active: false,
            spec_input_text: String::new(),
            active_preview: None,
            pending_preview_spec: None,
            pending_learn_ref: None,
            pending_profile_preview: None,
            lobes_modal_visible: false,
            lobes: Vec::new(),
            lobes_selected: 0,
            lobe_input_active: false,
            lobe_input_text: String::new(),
            namespace_input_active: false,
            namespace_input_text: String::new(),
            namespace_input_source: None,
            size: (80, 24),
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
        // Clamp selection in case lobes list shrank.
        self.lobes_selected = self.lobes_selected.min(self.lobes.len().saturating_sub(1));
        self.last_snapshot = Some(snapshot);
        self.rebuild_tree();
    }

    /// The melded sources with a row in the last drawn viewport, plus the
    /// selected row's source (TUI-87). A dependency row belongs to the source
    /// of the item it sits under (DEP-2 keeps edges within a source).
    // spec: TUI-87
    pub fn sources_on_screen(&self) -> std::collections::HashSet<String> {
        fn source_of(node: &TreeNode) -> Option<&str> {
            match node {
                TreeNode::Source(s) => Some(&s.name),
                TreeNode::KindBucket { source, .. } => Some(source),
                TreeNode::InstalledItem(i) => Some(&i.source),
                TreeNode::AvailableItem(a) => Some(&a.source),
                _ => None,
            }
        }
        // A dependency row takes the source of the nearest row above it that
        // has one.
        let owner = |idx: usize| {
            self.visible[..=idx]
                .iter()
                .rev()
                .find_map(|n| match n.node {
                    TreeNode::DepChild(_) => None,
                    ref other => Some(source_of(other)),
                })?
        };
        let start = self.scroll.get().min(self.visible.len());
        let end = (start + self.view_rows.get()).min(self.visible.len());
        let mut out: std::collections::HashSet<String> =
            (start..end).filter_map(owner).map(str::to_string).collect();
        if self.selected < self.visible.len()
            && let Some(s) = owner(self.selected)
        {
            out.insert(s.to_string());
        }
        out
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
                        // Expanding a suggested source triggers a preview (TUI-31).
                        // spec: TUI-31
                        self.pending_preview_spec = Some(sug.spec.clone());
                        self.set_status(format!("Previewing {}...", sug.name));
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
                        // Toggle-expand on a suggested source triggers a preview (TUI-31).
                        // spec: TUI-31
                        self.pending_preview_spec = Some(sug.spec.clone());
                        self.set_status(format!("Previewing {}...", sug.name));
                    } else if self.set_expanded(&node, None) {
                        self.rebuild_tree();
                    } else if !is_auto_expanded(&node.node) {
                        // Non-expandable non-auto node: still rebuild so the tree
                        // reflects any state changes (no-op in practice).
                        self.rebuild_tree();
                    }
                }
            }
            Intent::OpenDialog => {
                self.open_dialog();
            }
            Intent::JumpToSearch => {
                self.search_focused = true;
            }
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
            Intent::CancelAction => {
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
                    // Discard any active preview on decline (TUI-30).
                    // spec: TUI-30
                    self.active_preview = None;
                    // Drop any queued learn-preview request: declining installs
                    // nothing (DEP-41), so the closure tree is never fetched.
                    // spec: DEP-41
                    self.pending_learn_ref = None;
                }
            }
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
            // SpecInputSubmit: the event loop will call preview() and wire the result.
            // Handled in mod.rs event_loop, not here, because it requires I/O.
            Intent::SpecInputSubmit => {
                // Handled in mod.rs where I/O is available.
            }
            // Set a preview result (called by the event loop after preview() succeeds).
            // This creates a Meld PendingAction and shows the confirm modal.
            // spec: TUI-30
            Intent::PreviewReady { spec, name } => {
                self.spec_input_active = false;
                // Active preview already set by the event loop.
                let desc = format!("Preview: {} - confirm meld?", name);
                self.pending_action =
                    Some(PendingAction::new(ActionKind::meld(spec.clone()), desc));
                self.modal_visible = true;
                self.status = None;
                self.error = None;
            }
            // spec: TUI-30
            Intent::PreviewError { message } => {
                self.spec_input_active = false;
                self.spec_input_text.clear();
                self.active_preview = None;
                self.set_error(message);
            }
            // spec: TUI-64 - toggle the `?` keymap help overlay.
            Intent::ToggleHelp => {
                self.help_visible = !self.help_visible;
            }
            // --- Lobe management intents (TUI-23) ---

            // spec: TUI-23 CLI-111
            Intent::ActionLobes => {
                self.lobes_modal_visible = true;
                self.lobe_input_active = false;
                self.lobe_input_text.clear();
                // Clamp selection.
                self.lobes_selected = self.lobes_selected.min(self.lobes.len().saturating_sub(1));
            }
            // spec: TUI-23 CLI-112
            Intent::ActionLobeAdd => {
                if self.lobes_modal_visible {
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
            // LobeInputSubmit: handled in mod.rs (needs to trigger an action).
            Intent::LobeInputSubmit => {
                // Handled in mod.rs where action dispatch is available.
            }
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
            Intent::LobeSelectDown => {
                if self.lobes_selected + 1 < self.lobes.len() {
                    self.lobes_selected += 1;
                }
            }
            Intent::Quit => {
                self.quit = true;
            }
            _ => {}
        }
    }

    fn page_size(&self) -> usize {
        let h = self.size.1 as usize;
        h.saturating_sub(6).max(1)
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

    /// Return the actions available for `node`.  This is the single source of
    /// truth for prompt strings and learn-ref qualification; both the direct
    /// key-action paths (`initiate_*`) and the dialog builder (`open_dialog`,
    /// `source_dialog`) derive their actions from here.
    ///
    /// Returns an empty Vec for node types that carry no executable action
    /// (group headers, kind buckets, suggested sources, and installed groups).
    // spec: TUI-20 TUI-21 TUI-26
    fn node_actions(&self, node: &TreeNode) -> Vec<ItemAction> {
        match node {
            // spec: TUI-75 - the confirm description renders `display_key`
            // (sanitized), never the raw `key`; `item_key`/`ActionKind` below
            // still carry the raw `key`, since dispatch and dedup depend on
            // exact identity, not the display form.
            TreeNode::AvailableItem(item) => {
                let lr = learn_ref(&item.key, &item.source);
                vec![ItemAction {
                    kind: ActionKind::Learn {
                        item_key: item.key.clone(),
                        source: item.source.clone(),
                    },
                    description: format!("Install {} from {}?", item.display_key, item.source),
                    learn_ref: Some(lr),
                }]
            }
            TreeNode::InstalledItem(item) => {
                // spec: TUI-52 - warn about installed dependents in the confirm description
                // (DEP-60 adapted for the TUI's confirm-then-act flow).
                // spec: TUI-75 - the dependent list renders each dependent's
                // `display_key` (sanitized); membership itself is still tested
                // against the raw `item.key` (identity, TUI-50 dep keys).
                let dependents: Vec<String> = self
                    .last_snapshot
                    .as_ref()
                    .map(|snap| {
                        snap.installed
                            .iter()
                            .filter(|other| other.deps.contains(&item.key))
                            .map(|other| other.display_key.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let description = if dependents.is_empty() {
                    format!("Forget (uninstall) {}?", item.display_key)
                } else {
                    let count = dependents.len();
                    let list = dependents.join(", ");
                    if count == 1 {
                        format!(
                            "Forget (uninstall) {}? 1 installed item depends on it: {}",
                            item.display_key, list
                        )
                    } else {
                        format!(
                            "Forget (uninstall) {}? {count} installed items depend on it: {}",
                            item.display_key, list
                        )
                    }
                };
                vec![ItemAction {
                    kind: ActionKind::Forget {
                        item_key: item.key.clone(),
                    },
                    description,
                    learn_ref: None,
                }]
            }
            TreeNode::UnmanagedItem(item) => vec![ItemAction {
                kind: ActionKind::Forget {
                    item_key: item.key.clone(),
                },
                description: format!(
                    "Forget {} (NOT managed by mind: deletes your own file)?",
                    item.display_key
                ),
                learn_ref: None,
            }],
            TreeNode::Source(src) => {
                // All three Source actions are always returned (ungated); the
                // `source_dialog` builder applies the "omit when nothing to do"
                // gates for the dialog UX, while direct key-actions (`i`, `M`)
                // always queue a glob learn or unmeld regardless of current counts.
                let (installed, _available) = self.source_counts(&src.name);
                let mut actions = vec![ItemAction {
                    kind: ActionKind::Learn {
                        item_key: "*".to_string(),
                        source: src.name.clone(),
                    },
                    description: format!("Install all available items from {}?", src.name),
                    learn_ref: Some(learn_ref("*", &src.name)),
                }];
                if installed > 0 {
                    actions.push(ItemAction {
                        kind: ActionKind::Forget {
                            item_key: format!("{}#*", src.name),
                        },
                        description: format!(
                            "Uninstall all {installed} item(s) from {}?",
                            src.name
                        ),
                        learn_ref: None,
                    });
                }
                actions.push(ItemAction {
                    kind: ActionKind::Unmeld {
                        name: src.name.clone(),
                        forget: true,
                    },
                    description: format!("Unmeld {} and uninstall its items?", src.name),
                    learn_ref: None,
                });
                actions
            }
            // KindBucket: bulk install of one kind from one source.
            TreeNode::KindBucket { source, kind } => {
                let item_key = format!("{kind}:*");
                let lr = learn_ref(&item_key, source);
                vec![ItemAction {
                    kind: ActionKind::Learn {
                        item_key,
                        source: source.clone(),
                    },
                    description: format!("Install all {kind} items from {source}?"),
                    learn_ref: Some(lr),
                }]
            }
            TreeNode::AvailableGroup => {
                let lr = learn_ref("*", "");
                vec![ItemAction {
                    kind: ActionKind::Learn {
                        item_key: "*".to_string(),
                        source: String::new(),
                    },
                    description: "Install all available items?".to_string(),
                    learn_ref: Some(lr),
                }]
            }
            // InstalledGroup, UnmanagedGroup, SuggestedSource have no direct action.
            _ => vec![],
        }
    }

    /// Set `pending_action`, `pending_learn_ref`, and `modal_visible` from an
    /// `ItemAction`.  The single place that arms a confirm modal from an action.
    // spec: TUI-24 DEP-40
    fn arm(&mut self, a: ItemAction) {
        if let Some(ref lr) = a.learn_ref {
            self.pending_learn_ref = Some(lr.clone());
        }
        self.pending_action = Some(PendingAction::new(a.kind, a.description));
        self.modal_visible = true;
    }

    /// Initiate an install action for the selected node. On a single available
    /// item it installs that item; on a Source it installs every available item
    /// from that source (`<source>#*`); on a kind bucket every item of that kind
    /// (`<source>#<kind>:*`); on the Available group everything available (`*`).
    /// The glob goes through the same learn flow (closure preview + confirm), and
    /// `learn` skips anything already installed, so this is the interactive form
    /// of `learn '<source>#*'` (TUI-20).
    // spec: TUI-20
    fn initiate_learn(&mut self) {
        let Some(node) = self.visible.get(self.selected).cloned() else {
            return;
        };
        // Pick the first Learn action for this node.  node_actions is the single
        // source of truth for prompt strings and learn-ref qualification (DEP-40).
        // spec: TUI-20 DEP-40
        let action = self
            .node_actions(&node.node)
            .into_iter()
            .find(|a| matches!(a.kind, ActionKind::Learn { .. }));
        if let Some(a) = action {
            self.arm(a);
        }
    }

    /// Stash the dependency tree (computed by the I/O layer via
    /// `commands::learn_preview`) onto the pending Learn action so the confirm
    /// modal can render it (DEP-40). A no-op if there is no pending action.
    /// `tree` is the rendered closure tree; pass `None` when the closure adds no
    /// dependencies (the confirm then stays as before).
    // spec: DEP-40
    pub fn set_learn_dep_tree(&mut self, tree: Option<String>) {
        if let Some(pending) = self.pending_action.as_mut() {
            pending.dep_tree = tree;
        }
    }

    /// Initiate an uninstall action for the currently selected installed item.
    fn initiate_forget(&mut self) {
        let Some(node) = self.visible.get(self.selected).cloned() else {
            return;
        };
        // Pick the first Forget action for the selected node.  node_actions is the
        // single source of truth for the prompt string (including the unmanaged
        // warning); the action is keyed by the selected node so a collision between
        // a managed and unmanaged item of the same key resolves to the selected one.
        // spec: TUI-20 UNM-6
        let action = self
            .node_actions(&node.node)
            .into_iter()
            .find(|a| matches!(a.kind, ActionKind::Forget { .. }));
        if let Some(a) = action {
            self.arm(a);
        }
    }

    fn initiate_sync(&mut self) {
        self.pending_action = Some(PendingAction::new(
            ActionKind::Sync,
            "Sync all sources?".to_string(),
        ));
        self.modal_visible = true;
    }

    /// Whether `it` is out of date RIGHT NOW, bypassing the TUI-72 memo rather
    /// than trusting the (possibly memo-lagged) `SnapshotInstalled.stale` flag
    /// the last poll computed. If the poll already found it stale (content
    /// drift the memo did catch, or a rename -- rename detection is never
    /// memoized, so it is always as fresh as the last poll), that stands
    /// WITHOUT reverification -- see the false-positive note below. Otherwise,
    /// read `it`'s own `path`/`recorded_hash` (carried on the snapshot itself,
    /// M10: set in the same `load_inner` pass as every other field on this
    /// struct, so it is never staler than `last_snapshot` BY CONSTRUCTION, not
    /// by an argument about call ordering on a side index) and hash the path
    /// directly (`hash_path`, never the memo): this is the one extra disk read
    /// per installed item that closes the memo's display lag before it ever
    /// reaches the confirm modal (TUI-72's usability corner).
    ///
    /// FALSE POSITIVE (TUI-74): because an already-`stale` item returns `true`
    /// immediately with no reverification, an item whose memo-served drift was
    /// since reverted (edited, then edited back, before the next poll) stays
    /// in the confirm list as a phantom until the next poll clears
    /// `SnapshotInstalled.stale`. The no-sync apply then silently drops it
    /// (`upgrade_item_disposition` finds no real drift), so this is a display
    /// inaccuracy in the confirm list, not a correctness bug in what gets
    /// applied.
    ///
    /// H1: the hash here MUST be built with `it`'s own effective ignore set
    /// (`it.ignore`, carried on the snapshot from the same `load_inner` pass as
    /// `path`/`recorded_hash`, TUI-74/IGN-10), not `hash::hash_path`'s empty
    /// set. `it.recorded_hash` was computed with the item's ignores applied
    /// (`CatalogItem::content_hash`), so comparing against a hash computed with
    /// none would report permanent, unfixable drift for any item with declared
    /// ignores, and for every `path = "."` item (which always has a `.git`
    /// dir the IGN-2 built-ins exclude but an empty set would not).
    // spec: TUI-72 TUI-73 TUI-74 IGN-10
    fn is_actually_stale(it: &crate::tui::data::SnapshotInstalled) -> bool {
        if it.stale {
            return true;
        }
        match &it.path {
            Some(path) => {
                let ignore = crate::ignore::IgnoreSet::new(&it.ignore, &it.key)
                    .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
                crate::hash::hash_path_ignoring(path, &ignore)
                    .ok()
                    .is_none_or(|h| h != it.recorded_hash)
            }
            // No matching catalog item as of the last load/poll: nothing to
            // hash, and `stale` was already false for the same reason.
            None => false,
        }
    }

    /// Authoritative per-item pending-upgrade list for the confirm modal
    /// (TUI-63, TUI-72, TUI-73): recomputes staleness for every installed item
    /// via [`is_actually_stale`] rather than trusting the last poll's
    /// (possibly memo-lagged) `stale` flags. Returns the stale items
    /// themselves so `initiate_upgrade` can build both the display list and
    /// the exact key set the apply will be scoped to from ONE recompute.
    // spec: TUI-63 TUI-72 TUI-73
    fn recompute_stale_items(&self) -> Vec<&crate::tui::data::SnapshotInstalled> {
        let Some(snap) = &self.last_snapshot else {
            return Vec::new();
        };
        snap.installed
            .iter()
            .filter(|it| Self::is_actually_stale(it))
            .collect()
    }

    fn initiate_upgrade(&mut self) {
        let stale_items = self.recompute_stale_items();
        let keys: Vec<String> = stale_items.iter().map(|it| it.key.clone()).collect();
        // spec: TUI-75 - the confirm list renders each item's `display_key`
        // (sanitized); `keys` above (the apply scope) keeps the raw identity.
        let pending: Vec<String> = stale_items
            .iter()
            .map(|it| format!("{} ({})", it.display_key, it.source))
            .collect();
        let description = if pending.is_empty() {
            // Nothing is out of date; still confirm (mirrors the CLI, which
            // reports "nothing to upgrade" rather than silently no-op'ing).
            // spec: TUI-73 - the recompute above bypasses the TUI-72 memo, but
            // it is still only as fresh as the last SYNC: `u` itself never
            // fetches (a `no_sync` upgrade), so a bare "nothing is out of
            // date" would read as "you are current" even when upstream has
            // moved and nobody has synced yet. Name the qualifier and the
            // remedy explicitly.
            "Upgrade: nothing is out of date since the last sync. Press `s` to \
             sync and check for updates. Proceed with upgrade anyway?"
                .to_string()
        } else {
            format!(
                "Upgrade {} pending item(s)?\n\n{}",
                pending.len(),
                pending.join("\n")
            )
        };
        // spec: TUI-73 - the apply is given exactly `keys`, the same set just
        // listed above, so the applied set equals the confirmed set BY
        // CONSTRUCTION rather than by two independent computations (this one,
        // and whatever the apply would otherwise re-derive) happening to agree.
        self.pending_action = Some(PendingAction {
            kind: ActionKind::Upgrade,
            description,
            dep_tree: None,
            upgrade_keys: keys,
        });
        self.modal_visible = true;
    }

    fn initiate_meld(&mut self) {
        // Open the spec-input box for the user to type a repo spec (TUI-30).
        self.spec_input_active = true;
        self.spec_input_text.clear();
        self.set_status(
            "Enter a repo spec (plus any meld flags) and press Enter. Esc to cancel.".to_string(),
        );
    }

    /// Initiate a LobeAdd action from the current lobe_input_text (TUI-23).
    /// Called by mod.rs when the user submits the lobe-path input box.
    // spec: TUI-23 CLI-112
    pub fn submit_lobe_add(&mut self) {
        let path = self.lobe_input_text.trim().to_string();
        if path.is_empty() {
            // Empty input: cancel back to lobes list.
            self.lobe_input_active = false;
            self.lobe_input_text.clear();
            self.lobes_modal_visible = true;
            return;
        }
        self.lobe_input_active = false;
        self.lobe_input_text.clear();
        self.lobes_modal_visible = false;
        let desc = format!("Add agent home (lobe) \"{}\"?", path);
        self.pending_action = Some(PendingAction::new(ActionKind::LobeAdd { path }, desc));
        self.modal_visible = true;
    }

    fn initiate_unmeld(&mut self) {
        let Some(node) = self.visible.get(self.selected).cloned() else {
            return;
        };
        // Pick the Unmeld action for the selected Source node.  node_actions is the
        // single source of truth for the prompt string.
        // spec: TUI-21 TUI-24
        let action = self
            .node_actions(&node.node)
            .into_iter()
            .find(|a| matches!(a.kind, ActionKind::Unmeld { .. }));
        if let Some(a) = action {
            self.arm(a);
        }
    }

    /// Jump the cursor to the canonical item line for `target_key` (TUI-51).
    ///
    /// Searches the visible tree for a non-DepChild node (InstalledItem or
    /// AvailableItem) whose key equals `target_key`. If found, moves the cursor
    /// to it. If the node is not currently visible (its ancestors are collapsed),
    /// the method expands ancestors in the `collapsed` set so the node becomes
    /// visible, rebuilds the tree, and then sets the cursor.
    ///
    /// Returns true if the target was found and the cursor was moved.
    // spec: TUI-51
    fn jump_to_canonical_item(&mut self, target_key: &str) -> bool {
        // First try to find the node already visible.
        if let Some(idx) = self.visible.iter().position(|n| match &n.node {
            TreeNode::InstalledItem(it) => it.key == target_key,
            TreeNode::AvailableItem(it) => it.key == target_key,
            _ => false,
        }) {
            self.selected = idx;
            return true;
        }
        // The node is not currently visible: remove its ancestors from the
        // `collapsed` set to reveal it. Ancestors are Source and KindBucket nodes
        // that might be hiding the target item. We speculatively expand all
        // collapsed nodes and rebuild, then search again.
        // spec: TUI-51
        if !self.collapsed.is_empty() {
            self.collapsed.clear();
            self.rebuild_tree();
            if let Some(idx) = self.visible.iter().position(|n| match &n.node {
                TreeNode::InstalledItem(it) => it.key == target_key,
                TreeNode::AvailableItem(it) => it.key == target_key,
                _ => false,
            }) {
                self.selected = idx;
                return true;
            }
        }
        false
    }

    /// Open the details-and-actions dialog for the focused node (TUI-26). On a
    /// source or item it builds a dialog; on a group header, kind bucket, or
    /// suggested source there is no dialog, so Enter falls back to the existing
    /// toggle/preview behavior (TUI-11/TUI-31). On a dependency child (TUI-50),
    /// Enter jumps to that dependency's canonical item line (TUI-51).
    // spec: TUI-26 TUI-51
    fn open_dialog(&mut self) {
        let Some(node) = self.visible.get(self.selected).cloned() else {
            return;
        };
        self.error = None;
        self.status = None;

        // TUI-51: Enter on a DepChild jumps to the canonical item line rather
        // than opening a dialog.
        // spec: TUI-51
        if let TreeNode::DepChild(dep) = &node.node {
            if dep.is_cycle {
                // Cycle back-edges cannot be jumped to meaningfully via a cycle
                // marker; treat as no-op (the item line is elsewhere).
                return;
            }
            let key = dep.key.clone();
            if !self.jump_to_canonical_item(&key) {
                self.set_error(format!("Could not locate canonical line for {key}"));
            }
            return;
        }

        let dialog = match &node.node {
            TreeNode::AvailableItem(it) => {
                // node_actions is the single source for the Install action/description.
                let actions = self
                    .node_actions(&node.node)
                    .into_iter()
                    .map(|a| DialogAction::from_item_action("Install".to_string(), a))
                    .collect();
                Some(Dialog {
                    title: it.name.clone(),
                    detail: item_detail(
                        it.kind,
                        &it.source,
                        None,
                        false,
                        it.description.as_deref(),
                    ),
                    actions,
                    selected: 0,
                })
            }
            TreeNode::InstalledItem(it) => {
                let actions = self
                    .node_actions(&node.node)
                    .into_iter()
                    .map(|a| DialogAction::from_item_action("Forget".to_string(), a))
                    .collect();
                let mut detail = item_detail(
                    it.kind,
                    &it.source,
                    Some(&it.commit),
                    it.stale,
                    it.description.as_deref(),
                );
                // spec: TUI-78 PROF-29 -- name the profiles the item was
                // installed for, as `recall <item>` does, ahead of the
                // description block.
                if let Some(line) = self.item_profiles_line(&it.key) {
                    let at = detail
                        .iter()
                        .position(String::is_empty)
                        .unwrap_or(detail.len());
                    detail.insert(at, line);
                }
                // spec: TUI-83 -- the item's newest hook result, in the same
                // place (ahead of the description block).
                if let Some(line) = self.last_hook_line(&it.source, Some(&it.display_key)) {
                    let at = detail
                        .iter()
                        .position(String::is_empty)
                        .unwrap_or(detail.len());
                    detail.insert(at, line);
                }
                Some(Dialog {
                    title: it.name.clone(),
                    detail,
                    actions,
                    selected: 0,
                })
            }
            TreeNode::UnmanagedItem(it) => {
                let actions = self
                    .node_actions(&node.node)
                    .into_iter()
                    .map(|a| DialogAction::from_item_action("Forget".to_string(), a))
                    .collect();
                Some(Dialog {
                    title: it.name.clone(),
                    detail: vec![
                        format!("kind:   {}", it.kind.as_str()),
                        "not managed by mind".to_string(),
                    ],
                    actions,
                    selected: 0,
                })
            }
            TreeNode::Source(src) => Some(self.source_dialog(&src.name)),
            // Group headers, kind buckets, and suggested sources have no details
            // dialog: keep the existing toggle/preview on Enter.
            _ => None,
        };
        match dialog {
            Some(d) => self.dialog = Some(d),
            None => self.apply_intent(Intent::ToggleExpand),
        }
    }

    /// Build the source dialog: detail plus the actions valid for a source
    /// (install all available, uninstall all installed, unmeld), gated on whether
    /// there is anything to install/uninstall (TUI-26). Also shows the source's
    /// effective namespace prefix (TUI-53, NS-1), editable when no items are
    /// installed, read-only with a lock note when any are installed (NS-30).
    // spec: TUI-26 TUI-53
    fn source_dialog(&self, name: &str) -> Dialog {
        let (installed, available) = self.source_counts(name);

        // NS-1: effective prefix = consumer alias, else [source].prefix, else none.
        // spec: TUI-53 NS-1
        let effective_prefix = self
            .last_snapshot
            .as_ref()
            .and_then(|s| s.source_namespaces.get(name))
            .and_then(|p| p.as_deref())
            .unwrap_or("(none)");

        // Build the detail lines: always include source, counts, and namespace.
        // When items are installed, add a lock note (NS-30, CLI-161).
        let mut detail = vec![
            format!("source:    {name}"),
            format!("installed: {installed}"),
            format!("available: {available}"),
            format!("namespace: {effective_prefix}"),
        ];
        // spec: HOME-13 -- a source in an extra mind home names it.
        if let Some(home) = self
            .last_snapshot
            .as_ref()
            .and_then(|s| s.source_homes.get(name))
        {
            detail.push(format!("home:      {}", home.display()));
        }
        if installed > 0 {
            detail.push("  locked: forget all items to change namespace".to_string());
        }
        // spec: TUI-78 PROF-29 -- the declared profiles, enabled ones marked.
        let profiles = self
            .last_snapshot
            .as_ref()
            .and_then(|s| s.source_profiles.get(name))
            .cloned();
        if let Some(p) = &profiles {
            let listed: Vec<String> = p
                .declared
                .iter()
                .map(|d| {
                    if p.enabled.contains(d) {
                        format!("{d} (enabled)")
                    } else {
                        d.clone()
                    }
                })
                .collect();
            detail.push(format!("profiles:  {}", listed.join(", ")));
        }
        // spec: TUI-83 -- the source's newest source-hook result.
        if let Some(line) = self.last_hook_line(name, None) {
            detail.push(line);
        }

        // Build the actions list. When no items are installed, offer "Set namespace"
        // first so the user can set the prefix before installing (NS-30).
        // spec: TUI-53 NS-30
        let mut actions: Vec<DialogAction> = Vec::new();
        if installed == 0 {
            actions.push(DialogAction {
                label: "Set namespace".to_string(),
                kind: ActionKind::SetNamespace {
                    source: name.to_string(),
                },
                description: format!("Set namespace prefix for {name}"),
                learn_ref: None,
            });
        }

        // Add the standard source actions (install/uninstall/unmeld).
        let standard: Vec<DialogAction> = self
            .node_actions(&TreeNode::Source(crate::tui::tree::SourceInfo {
                name: name.to_string(),
                installed: installed > 0,
            }))
            .into_iter()
            .filter_map(|a| {
                let include = match &a.kind {
                    ActionKind::Learn { .. } => available > 0,
                    ActionKind::Forget { .. } => installed > 0,
                    ActionKind::Unmeld { .. } => true,
                    _ => false,
                };
                if !include {
                    return None;
                }
                let label = match &a.kind {
                    ActionKind::Learn { .. } => {
                        format!("Install all available ({available})")
                    }
                    ActionKind::Forget { .. } => {
                        format!("Uninstall all installed ({installed})")
                    }
                    ActionKind::Unmeld { .. } => "Unmeld".to_string(),
                    _ => String::new(),
                };
                Some(DialogAction::from_item_action(label, a))
            })
            .collect();
        actions.extend(standard);

        // spec: TUI-78 -- one Enable or Disable action per declared profile,
        // ahead of Unmeld so the destructive source action stays last.
        if let Some(p) = &profiles {
            let at = actions
                .iter()
                .position(|a| matches!(a.kind, ActionKind::Unmeld { .. }))
                .unwrap_or(actions.len());
            let profile_actions = p.declared.iter().map(|d| {
                if p.enabled.contains(d) {
                    DialogAction {
                        label: format!("Disable profile {d}"),
                        kind: ActionKind::DisableProfile {
                            source: name.to_string(),
                            profile: d.clone(),
                        },
                        description: format!(
                            "Disable profile '{d}' of {name}? Items installed only for \
                             disabled profiles are forgotten."
                        ),
                        learn_ref: None,
                    }
                } else {
                    DialogAction {
                        label: format!("Enable profile {d}"),
                        kind: ActionKind::EnableProfile {
                            source: name.to_string(),
                            profile: d.clone(),
                        },
                        description: format!("Enable profile '{d}' of {name}?"),
                        learn_ref: None,
                    }
                }
            });
            // spec: TUI-79 -- install what the enabled profiles want, as
            // opposed to everything the source offers.
            let install_enabled = (!p.enabled.is_empty()).then(|| {
                let names = p.enabled.join(", ");
                DialogAction {
                    label: format!("Install enabled profiles ({names})"),
                    kind: ActionKind::InstallProfiles {
                        source: name.to_string(),
                        profiles: p.enabled.clone(),
                    },
                    description: format!(
                        "Install the members of {name}'s enabled profiles ({names})?"
                    ),
                    learn_ref: None,
                }
            });
            let tail = actions.split_off(at);
            actions.extend(profile_actions);
            actions.extend(tail);
            // Ahead of Install-all: the profile-aware install comes first.
            if let Some(a) = install_enabled {
                let first_install = actions
                    .iter()
                    .position(|a| matches!(a.kind, ActionKind::Learn { .. }))
                    .unwrap_or(at);
                actions.insert(first_install, a);
            }
        }

        Dialog {
            title: name.to_string(),
            detail,
            actions,
            selected: 0,
        }
    }

    /// A dialog's last-hook line (TUI-83): the newest history record for the
    /// source's own hooks (`item` None) or for one installed item (`item` its
    /// display key), as `hooks history` would show it. `None` when the history
    /// holds no such record.
    // spec: TUI-83
    fn last_hook_line(&self, source: &str, item: Option<&str>) -> Option<String> {
        let source = crate::sanitize::strip_ansi(source);
        let r = self
            .last_snapshot
            .as_ref()?
            .hook_results
            .iter()
            .rev()
            .find(|r| r.source == source && r.item.as_deref() == item)?;
        let label = match r.item {
            Some(_) => String::new(),
            None => format!(" '{}'", r.label),
        };
        let status = if r.outcome.ran() {
            format!(" ({})", r.status_text())
        } else {
            String::new()
        };
        Some(format!(
            "last hook: {} {}{label}{status} {}",
            r.outcome.as_str(),
            r.event,
            r.at
        ))
    }

    /// The item dialog's profiles line (TUI-78, PROF-29): the profiles an
    /// installed item was installed for, noting when it was also asked for by
    /// name (PROF-20). `None` for an item no profile installed.
    fn item_profiles_line(&self, key: &str) -> Option<String> {
        let it = self
            .last_snapshot
            .as_ref()?
            .installed
            .iter()
            .find(|i| i.key == key)?;
        if it.profiles.is_empty() {
            return None;
        }
        let by_name = if it.explicit {
            " (also installed by name)"
        } else {
            ""
        };
        Some(format!("profiles: {}{by_name}", it.profiles.join(", ")))
    }

    /// Count a source's installed items and its not-yet-installed available items
    /// from the last snapshot (TUI-26).
    fn source_counts(&self, name: &str) -> (usize, usize) {
        let Some(snap) = &self.last_snapshot else {
            return (0, 0);
        };
        let installed = snap.installed.iter().filter(|i| i.source == name).count();
        let installed_keys: std::collections::HashSet<&String> =
            snap.installed.iter().map(|i| &i.key).collect();
        let available = snap
            .available
            .iter()
            .filter(|a| a.source == name && !installed_keys.contains(&a.key))
            .count();
        (installed, available)
    }

    /// Move the dialog's action highlight up (TUI-26). No-op when no dialog is open.
    pub fn dialog_up(&mut self) {
        if let Some(d) = self.dialog.as_mut()
            && d.selected > 0
        {
            d.selected -= 1;
        }
    }

    /// Move the dialog's action highlight down (TUI-26).
    pub fn dialog_down(&mut self) {
        if let Some(d) = self.dialog.as_mut()
            && d.selected + 1 < d.actions.len()
        {
            d.selected += 1;
        }
    }

    /// Dismiss the dialog without acting (TUI-26).
    pub fn close_dialog(&mut self) {
        self.dialog = None;
    }

    /// Run the highlighted dialog action: stash it as the pending action behind
    /// the confirm modal (TUI-24) and close the dialog. For an Install it also
    /// arms the dependency-closure preview (DEP-40) by setting `pending_learn_ref`,
    /// which the event loop consumes exactly as it does for the direct `i` action.
    ///
    /// SetNamespace is intercepted here and opens the namespace-input overlay
    /// instead of the confirm modal (TUI-53).
    // spec: TUI-26 TUI-53
    pub fn activate_dialog(&mut self) {
        let Some(d) = self.dialog.take() else {
            return;
        };
        let sel = d.selected;
        let Some(action) = d.actions.into_iter().nth(sel) else {
            return;
        };

        // TUI-53: SetNamespace bypasses the confirm-modal flow and opens the
        // namespace-input overlay directly (no confirm step needed for a metadata
        // edit that only changes the alias, not installed items).
        // spec: TUI-53
        if let ActionKind::SetNamespace { ref source } = action.kind {
            self.namespace_input_active = true;
            self.namespace_input_source = Some(source.clone());
            self.namespace_input_text.clear();
            return;
        }

        if let Some(lr) = &action.learn_ref {
            self.pending_learn_ref = Some(lr.clone());
        }
        // TUI-78: a profile change arms its install/removal preview, computed
        // by the event loop (I/O) before the confirm modal is drawn.
        match &action.kind {
            ActionKind::EnableProfile { source, profile }
            | ActionKind::DisableProfile { source, profile } => {
                self.pending_profile_preview = Some(ProfilePreviewRequest {
                    source: source.clone(),
                    profiles: vec![profile.clone()],
                    enable: matches!(action.kind, ActionKind::EnableProfile { .. }),
                });
            }
            // spec: TUI-79
            ActionKind::InstallProfiles { source, profiles } => {
                self.pending_profile_preview = Some(ProfilePreviewRequest {
                    source: source.clone(),
                    profiles: profiles.clone(),
                    enable: true,
                });
            }
            _ => {}
        }
        self.pending_action = Some(PendingAction::new(action.kind, action.description));
        self.modal_visible = true;
    }

    /// Append a profile change's preview (TUI-78) to the pending action's
    /// confirm description: what enabling installs, or what disabling forgets
    /// and keeps for a dependent (DEP-60). An error (a profile the source no
    /// longer declares, a broken table) cancels the action and is surfaced
    /// inline (TUI-24), so the user never confirms a change that cannot run.
    // spec: TUI-78
    pub fn apply_profile_preview(
        &mut self,
        preview: crate::error::Result<crate::commands::ProfileChangePreview>,
    ) {
        let preview = match preview {
            Ok(p) => p,
            Err(e) => {
                self.pending_action = None;
                self.modal_visible = false;
                self.set_error(format!("{e}"));
                return;
            }
        };
        let Some(action) = self.pending_action.as_mut() else {
            return;
        };
        let mut extra = String::new();
        let section = |title: &str, keys: &[String]| {
            let mut s = format!("\n\n{title}:");
            for k in keys {
                s.push_str("\n  ");
                s.push_str(k);
            }
            s
        };
        match &action.kind {
            ActionKind::EnableProfile { .. } if preview.install.is_empty() => {
                extra.push_str("\n\nNothing new to install; the profile is recorded.");
            }
            ActionKind::EnableProfile { .. } => {
                extra.push_str(&section("Installs", &preview.install));
            }
            // spec: TUI-79
            ActionKind::InstallProfiles { .. } if preview.install.is_empty() => {
                extra.push_str("\n\nNothing to install; every member is installed.");
            }
            ActionKind::InstallProfiles { .. } => {
                extra.push_str(&section("Installs", &preview.install));
            }
            ActionKind::DisableProfile { .. } => {
                if preview.remove.is_empty() {
                    extra.push_str("\n\nNo items are forgotten.");
                } else {
                    extra.push_str(&section("Forgets", &preview.remove));
                }
                if !preview.kept.is_empty() {
                    extra.push_str(&section("Kept (another item depends on it)", &preview.kept));
                }
            }
            _ => {}
        }
        action.description.push_str(&extra);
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
        let crate::error::MindError::LinkOccupied { path } = error else {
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

    /// User pressed Enter/Return to confirm the pending action.
    pub fn confirm_selected(&mut self) {
        if self.modal_visible {
            // The event loop will handle ConfirmAction
        } else if let Some(node) = self.visible.get(self.selected).cloned() {
            // Toggle expand on Enter, routing by node type (spec: TUI-11).
            if let TreeNode::SuggestedSource(ref sug) = node.node {
                // Enter on a SuggestedSource triggers a preview (TUI-31).
                // spec: TUI-31
                self.pending_preview_spec = Some(sug.spec.clone());
                self.set_status(format!("Previewing {}...", sug.name));
            } else if self.set_expanded(&node, None) {
                self.rebuild_tree();
            }
        }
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

    pub fn set_error(&mut self, s: String) {
        self.error = Some(s);
        self.status = None;
        self.mutating = false;
    }

    pub fn set_size(&mut self, w: u16, h: u16) {
        self.size = (w, h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kind::ItemKind;
    use crate::tui::data::{Snapshot, SnapshotAvailable, SnapshotInstalled};

    fn make_snapshot() -> Snapshot {
        Snapshot {
            installed: vec![SnapshotInstalled {
                key: "skill:review".to_string(),
                display_key: "skill:review".to_string(),
                name: "review".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Skill,
                commit: "abc12345".to_string(),
                description: Some("Review skill".to_string()),
                deps: vec![],
                stale: false,
                path: None,
                recorded_hash: String::new(),
                ignore: vec![],
                profiles: vec![],
                explicit: false,
            }],
            available: vec![SnapshotAvailable {
                key: "agent:dev".to_string(),
                display_key: "agent:dev".to_string(),
                name: "dev".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Agent,
                description: Some("Dev agent".to_string()),
                path: std::path::PathBuf::from("/fake/path"),
                deps: vec![],
            }],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: std::collections::HashMap::new(),
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        }
    }

    #[test]
    fn new_app_seeds_from_cli_args() {
        // spec: TUI-2
        let app = App::new(
            "review".to_string(),
            Some(ItemKind::Skill),
            Some("src".to_string()),
        );
        assert_eq!(app.search, "review");
        assert_eq!(app.kind_filter, Some(ItemKind::Skill));
        assert_eq!(app.source_filter, Some("src".to_string()));
    }

    #[test]
    fn apply_snapshot_populates_visible_tree() {
        // spec: TUI-12 TUI-13
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        // Should have at least the group headers + some items
        assert!(
            !app.visible.is_empty(),
            "tree should be non-empty after snapshot"
        );
    }

    #[test]
    fn move_down_advances_selection() {
        // spec: TUI-11
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.selected = 0;
        let initial = app.selected;
        if app.visible.len() > 1 {
            app.apply_intent(Intent::MoveDown);
            assert_eq!(
                app.selected,
                initial + 1,
                "MoveDown should advance selection"
            );
        }
    }

    #[test]
    fn move_up_does_not_go_below_zero() {
        // spec: TUI-11
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.selected = 0;
        app.apply_intent(Intent::MoveUp);
        assert_eq!(app.selected, 0, "MoveUp at top should stay at 0");
    }

    #[test]
    fn move_down_clamped_at_end() {
        // spec: TUI-11
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let last = app.visible.len().saturating_sub(1);
        app.selected = last;
        app.apply_intent(Intent::MoveDown);
        assert_eq!(app.selected, last, "MoveDown at bottom should stay at last");
    }

    #[test]
    fn page_up_clears_status_and_error() {
        // spec: TUI-11 - PageUp must clear a stale status/error exactly as MoveUp does.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        // Position somewhere in the middle so PageUp has room to move.
        app.selected = app.visible.len().saturating_sub(1);
        app.status = Some("stale status".to_string());
        app.error = Some("stale error".to_string());
        app.apply_intent(Intent::PageUp);
        assert!(app.status.is_none(), "PageUp must clear status");
        assert!(app.error.is_none(), "PageUp must clear error");
    }

    #[test]
    fn page_down_clears_status_and_error() {
        // spec: TUI-11 - PageDown must clear a stale status/error exactly as MoveDown does.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.selected = 0;
        app.status = Some("stale status".to_string());
        app.error = Some("stale error".to_string());
        app.apply_intent(Intent::PageDown);
        assert!(app.status.is_none(), "PageDown must clear status");
        assert!(app.error.is_none(), "PageDown must clear error");
    }

    #[test]
    fn search_filters_tree() {
        // spec: TUI-14
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let all_count = app.visible.len();

        // Expand first to get items visible
        app.search = "zzznomatch".to_string();
        app.rebuild_tree();
        // Either fewer nodes or the same (headers may remain)
        // The key assertion: no actual item node matches the query (an
        // EmptyState call-to-action row legitimately echoes the query back,
        // TUI-68, so this checks item/source nodes specifically rather than
        // "no visible label contains the search string" -- that would fail on
        // the CTA row's own "no items match 'zzznomatch'" text, which is the
        // intended new behavior, not a leaked non-matching item).
        // spec: TUI-68
        let matched: Vec<_> = app
            .visible
            .iter()
            .filter(|n| {
                matches!(
                    &n.node,
                    crate::tui::tree::TreeNode::InstalledItem(_)
                        | crate::tui::tree::TreeNode::AvailableItem(_)
                        | crate::tui::tree::TreeNode::Source(_)
                ) && n.label.contains("zzznomatch")
            })
            .collect();
        assert!(
            matched.is_empty(),
            "non-matching items should be hidden: {:?}",
            app.visible.iter().map(|n| &n.label).collect::<Vec<_>>()
        );
        // And the empty-state call-to-action row IS shown (TUI-68).
        assert!(
            app.visible
                .iter()
                .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::EmptyState(_))),
            "a search with no matches must show a call-to-action row: {:?}",
            app.visible.iter().map(|n| &n.label).collect::<Vec<_>>()
        );
        let _ = all_count;
    }

    #[test]
    fn expand_toggles_correct_set_for_node_type() {
        // spec: TUI-11 - Expand routes to the correct state set depending on the
        // node type: auto-expanded nodes (Source, KindBucket) use `collapsed`;
        // non-auto nodes (InstalledItem children) use `expanded`.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());

        // Find a Source or KindBucket node (auto-expanded).
        if let Some(idx) = app.visible.iter().position(|n| {
            matches!(
                &n.node,
                crate::tui::tree::TreeNode::Source(_)
                    | crate::tui::tree::TreeNode::KindBucket { .. }
            ) && n.expandable
        }) {
            app.selected = idx;
            let id = app.visible[idx].id.clone();
            // First collapse it so Expand has something to do.
            app.collapsed.insert(id.clone());
            app.rebuild_tree();
            if let Some(new_idx) = app.visible.iter().position(|n| n.id == id) {
                app.selected = new_idx;
                app.apply_intent(Intent::Expand);
                assert!(
                    !app.collapsed.contains(&id),
                    "Expand on an auto-expanded node must remove it from the collapsed set"
                );
                assert!(
                    !app.expanded.contains(&id),
                    "Expand on an auto-expanded node must NOT touch the expanded set"
                );
            }
        }
    }

    #[test]
    fn collapse_adds_to_collapsed_set_for_auto_expanded_nodes() {
        // spec: TUI-11 - Collapse on an auto-expanded node (Source, KindBucket)
        // inserts the id into the `collapsed` set, not the `expanded` set. The
        // children are then hidden on the next flatten.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());

        // Find a Source or KindBucket node.
        if let Some(idx) = app.visible.iter().position(|n| {
            matches!(
                &n.node,
                crate::tui::tree::TreeNode::Source(_)
                    | crate::tui::tree::TreeNode::KindBucket { .. }
            ) && n.expandable
        }) {
            app.selected = idx;
            let id = app.visible[idx].id.clone();
            app.apply_intent(Intent::Collapse);
            assert!(
                app.collapsed.contains(&id),
                "Collapse on an auto-expanded node must add it to the collapsed set"
            );
            assert!(
                !app.expanded.contains(&id),
                "Collapse on an auto-expanded node must NOT touch the expanded set"
            );
        }
    }

    #[test]
    fn snapshot_preserves_selection_across_refresh() {
        // spec: TUI-15
        let mut app = App::new(String::new(), None, None);
        let snap1 = make_snapshot();
        app.apply_snapshot(snap1);
        if !app.visible.is_empty() {
            app.selected = 0;
            let id = app.visible[0].id.clone();
            // Apply an equivalent snapshot again (forced, bypassing the gate).
            let snap2 = make_snapshot();
            app.apply_snapshot(snap2);
            // Selection should still point to same id if it exists
            if let Some(idx) = app.visible.iter().position(|n| n.id == id) {
                assert_eq!(
                    app.selected, idx,
                    "selection should be preserved by ID after refresh"
                );
            }
        }
    }

    #[test]
    fn refresh_preserves_search_and_expansion_state() {
        // spec: TUI-15 - a refresh (a genuinely changed snapshot) must preserve the
        // user's search query and expansion set, not just the selection. Otherwise
        // the once-a-second poll would wipe what the user is doing.
        let mut app = App::new(String::new(), None, None);
        let snap1 = make_snapshot();
        app.apply_snapshot(snap1);

        // Establish search + expansion state.
        app.search = "dev".to_string();
        if let Some(idx) = app.visible.iter().position(|n| n.expandable) {
            let id = app.visible[idx].id.clone();
            app.expanded.insert(id);
        }
        app.rebuild_tree();
        let search_before = app.search.clone();
        let expanded_before = app.expanded.clone();

        // A genuinely changed snapshot arrives (another process touched disk).
        let mut snap2 = make_snapshot();
        snap2.installed.pop();
        app.apply_snapshot_if_changed(snap2);

        assert_eq!(
            app.search, search_before,
            "search query must survive a refresh"
        );
        assert_eq!(
            app.expanded, expanded_before,
            "expansion set must survive a refresh"
        );
        // And the search filter is still in effect after the refresh.
        let has_unfiltered = app.visible.iter().any(|n| {
            matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(i) if i.name == "review")
        });
        assert!(
            !has_unfiltered,
            "the preserved 'dev' search must still hide non-matching items"
        );
    }

    #[test]
    fn pending_action_set_and_taken() {
        // spec: TUI-24
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(
            ActionKind::Sync,
            "Sync all?".to_string(),
        ));
        app.modal_visible = true;
        let taken = app.take_pending_action();
        assert!(
            taken.is_some(),
            "take_pending_action should return the pending action"
        );
        assert!(
            app.pending_action.is_none(),
            "pending_action should be cleared after take"
        );
        assert!(!app.modal_visible, "modal should be hidden after take");
        assert!(app.mutating, "mutating should be true while action runs");
    }

    #[test]
    fn successful_action_clears_mutating_so_poll_rearms() {
        // spec: TUI-15 - the success path (take_pending_action sets mutating,
        // then apply_snapshot applies the refreshed data) MUST clear the
        // mutating flag. Otherwise the once-a-second poll, gated on
        // `!is_mutating()`, stops forever after the first successful action.
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(
            ActionKind::Sync,
            "Sync all?".to_string(),
        ));
        app.modal_visible = true;

        // Confirm the action: this is what the `y` path does before executing.
        let taken = app.take_pending_action();
        assert!(taken.is_some(), "confirm should yield the pending action");
        assert!(app.is_mutating(), "mutating is set while the action runs");

        // The action succeeded and produced a snapshot; the success path in
        // handle_key applies it. Applying any snapshot must re-arm the poll.
        app.apply_snapshot(make_snapshot());
        assert!(
            !app.is_mutating(),
            "a successful snapshot-applying refresh must clear mutating"
        );
    }

    #[test]
    fn cancel_action_clears_pending() {
        // spec: TUI-24
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(ActionKind::Sync, "Sync?".to_string()));
        app.modal_visible = true;
        app.apply_intent(Intent::CancelAction);
        assert!(app.pending_action.is_none());
        assert!(!app.modal_visible);
    }

    #[test]
    fn apply_snapshot_if_changed_is_noop_when_data_is_identical() {
        // spec: TUI-15 - the poll tick gates re-application on snapshot VALUE.
        // An unchanged poll (the common case, once a second) must NOT rebuild:
        // a rebuild re-derives the tree and would churn every tick for nothing.
        // This is the case the old `generation` counter could never detect,
        // because `data::load` minted a fresh counter value on every call.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());

        // Move selection and expand a node so we can detect an unwanted rebuild.
        let expandable_idx = app.visible.iter().position(|n| n.expandable);
        if let Some(idx) = expandable_idx {
            app.selected = idx;
            let id = app.visible[idx].id.clone();
            app.expanded.insert(id);
        }
        app.rebuild_tree();
        let selected_before = app.selected;
        let expanded_before = app.expanded.clone();
        let visible_before: Vec<String> = app.visible.iter().map(|n| n.id.clone()).collect();

        // An IDENTICAL snapshot: must be ignored (no rebuild).
        app.apply_snapshot_if_changed(make_snapshot());

        assert_eq!(
            app.selected, selected_before,
            "selection must be unchanged on an identical snapshot"
        );
        assert_eq!(
            app.expanded, expanded_before,
            "expansion must be unchanged on an identical snapshot"
        );
        let visible_after: Vec<String> = app.visible.iter().map(|n| n.id.clone()).collect();
        assert_eq!(
            visible_after, visible_before,
            "tree must NOT be rebuilt when the snapshot is unchanged"
        );
    }

    #[test]
    fn sources_on_screen_are_the_viewport_rows_and_the_selection() {
        // spec: TUI-87
        let row = |node: TreeNode| FlatNode {
            id: String::new(),
            label: String::new(),
            depth: 1,
            expandable: false,
            expanded: false,
            node,
        };
        let source = |name: &str| {
            row(TreeNode::Source(crate::tui::tree::SourceInfo {
                name: name.into(),
                installed: false,
            }))
        };
        let bucket = |name: &str| {
            row(TreeNode::KindBucket {
                source: name.into(),
                kind: ItemKind::Skill,
            })
        };
        let dep = || {
            row(TreeNode::DepChild(crate::tui::tree::DepChildInfo {
                key: "agent:x".into(),
                name: "x".into(),
                is_cycle: false,
            }))
        };
        let mut app = App::new(String::new(), None, None);
        app.visible = vec![
            row(TreeNode::AvailableGroup),
            source("a"),
            bucket("b"),
            dep(),
            source("c"),
            source("d"),
        ];
        let names = |app: &App| {
            let mut v: Vec<String> = app.sources_on_screen().into_iter().collect();
            v.sort();
            v
        };
        // Rows 2..4 are on screen: `b`, and the dep row under it.
        app.scroll.set(2);
        app.view_rows.set(2);
        app.selected = 2;
        assert_eq!(names(&app), ["b"]);
        // A dep row scrolled to the top still names its owner's source.
        app.scroll.set(3);
        app.view_rows.set(2);
        app.selected = 3;
        assert_eq!(names(&app), ["b", "c"]);
        // The selection counts even off the viewport.
        app.selected = 5;
        assert_eq!(names(&app), ["b", "c", "d"]);
        // A group header names no source.
        app.scroll.set(0);
        app.view_rows.set(1);
        app.selected = 0;
        assert!(names(&app).is_empty());
    }

    #[test]
    fn only_an_out_of_band_snapshot_bumps_the_epoch() {
        // spec: TUI-86 -- an action's reload invalidates polls in flight; a
        // poll result itself does not, or each poll would discard the next.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let epoch = app.snapshot_epoch;
        app.apply_snapshot_if_changed(Snapshot::default());
        assert_eq!(app.snapshot_epoch, epoch, "a poll result keeps the epoch");
        assert_eq!(app.last_snapshot, Some(Snapshot::default()));
        app.apply_snapshot(make_snapshot());
        assert_eq!(app.snapshot_epoch, epoch + 1, "an action's reload bumps it");
    }

    #[test]
    fn apply_snapshot_if_changed_rebuilds_when_data_differs() {
        // spec: TUI-15 - the contrast case: a genuinely different snapshot IS
        // applied, so an on-disk change (e.g. an item removed by another
        // process) shows up on the next tick.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let had_installed = app
            .visible
            .iter()
            .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)));
        assert!(had_installed, "fixture should start with an installed item");

        // Installed list emptied: a real change, so it must be applied.
        let mut snap2 = make_snapshot();
        snap2.installed.clear();
        app.apply_snapshot_if_changed(snap2);
        let still_installed = app
            .visible
            .iter()
            .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)));
        assert!(
            !still_installed,
            "a changed snapshot must rebuild and reflect the new data"
        );
    }

    #[test]
    fn forget_initiates_a_confirm_gated_pending_action() {
        // spec: TUI-24 - forget (a destructive uninstall) must not run immediately:
        // it sets a pending action and shows the confirm modal. The action is only
        // released by take_pending_action (the `y` path), so nothing mutates without
        // an explicit confirmation.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        // Select the installed item.
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)))
            .expect("installed item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        assert!(
            app.modal_visible,
            "forget must open a confirm modal (destructive gating)"
        );
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");
        assert!(
            matches!(&pending.kind, ActionKind::Forget { item_key } if item_key == "skill:review"),
            "pending action should be Forget for the selected item"
        );
        // Declining (n) must clear it WITHOUT mutating.
        app.apply_intent(Intent::CancelAction);
        assert!(
            app.pending_action.is_none(),
            "decline clears the pending forget"
        );
        assert!(!app.modal_visible);
    }

    #[test]
    fn forget_on_unmanaged_item_sets_confirm_gated_forget() {
        // spec: UNM-6 - the forget action is available from the unmanaged group:
        // selecting an unmanaged item and forgetting it opens a confirm modal with
        // a Forget action keyed by `kind:name` (the ref commands::forget resolves
        // to the unmanaged item per UNM-4), so nothing mutates without confirmation.
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.unmanaged = vec![crate::tui::data::SnapshotUnmanaged {
            key: "skill:hand-written".to_string(),
            display_key: "skill:hand-written".to_string(),
            name: "hand-written".to_string(),
            kind: ItemKind::Skill,
            paths: vec![std::path::PathBuf::from("/lobe/skills/hand-written")],
        }];
        app.apply_snapshot(snap);
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::UnmanagedItem(_)))
            .expect("unmanaged item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        assert!(app.modal_visible, "forget must open a confirm modal");
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");
        assert!(
            matches!(&pending.kind, ActionKind::Forget { item_key } if item_key == "skill:hand-written"),
            "pending action should be Forget keyed by the unmanaged item's kind:name"
        );
        assert!(
            pending.description.contains("NOT managed by mind"),
            "the confirm prompt must warn the item is not mind-managed: {:?}",
            pending.description
        );
    }

    #[test]
    fn forget_on_unmanaged_collision_keys_unmanaged_node_with_warning() {
        // spec: UNM-6 - when an unmanaged item shares its kind:name with a managed
        // installed item, selecting the UNMANAGED node and forgetting must build a
        // Forget keyed by that kind:name AND carry the not-mind-managed warning
        // (the unmanaged branch), proving the action is driven by the selected
        // node, not by a name lookup that could hit the managed item first.
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot(); // installs managed skill:review
        snap.unmanaged = vec![crate::tui::data::SnapshotUnmanaged {
            key: "skill:review".to_string(),
            display_key: "skill:review".to_string(),
            name: "review".to_string(),
            kind: ItemKind::Skill,
            paths: vec![std::path::PathBuf::from("/lobe/skills/review")],
        }];
        app.apply_snapshot(snap);
        // Select the UNMANAGED review (not the managed one of the same key).
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::UnmanagedItem(_)))
            .expect("unmanaged item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");
        assert!(
            matches!(&pending.kind, ActionKind::Forget { item_key } if item_key == "skill:review"),
            "Forget must be keyed by the unmanaged item's kind:name"
        );
        assert!(
            pending.description.contains("NOT managed by mind"),
            "the unmanaged branch must warn it is not mind-managed even when a \
             managed item shares the key: {:?}",
            pending.description
        );
    }

    #[test]
    fn forget_on_managed_item_omits_unmanaged_warning() {
        // spec: UNM-6 - control for the collision test: forgetting a MANAGED item
        // uses the uninstall prompt and must NOT carry the unmanaged warning, so
        // the two branches are distinguishable by their prompt text.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)))
            .expect("installed item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");
        assert!(
            !pending.description.contains("NOT managed by mind"),
            "the managed forget prompt must not claim the item is unmanaged: {:?}",
            pending.description
        );
    }

    #[test]
    fn forget_with_dependents_includes_warning_in_description() {
        // spec: TUI-52 - forgetting an item that other installed items depend on
        // must surface the dependent keys in the confirm description.
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        // Add a second installed item that depends on skill:review.
        snap.installed.push(SnapshotInstalled {
            key: "skill:do".to_string(),
            display_key: "skill:do".to_string(),
            name: "do".to_string(),
            source: "local/agents".to_string(),
            kind: ItemKind::Skill,
            commit: "def67890".to_string(),
            description: None,
            deps: vec!["skill:review".to_string()],
            stale: false,
            path: None,
            recorded_hash: String::new(),
            ignore: vec![],
            profiles: vec![],
            explicit: false,
        });
        app.apply_snapshot(snap);
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(i) if i.key == "skill:review"))
            .expect("skill:review must be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");
        assert!(
            pending.description.contains("skill:do"),
            "confirm description must list the dependent: {:?}",
            pending.description
        );
        assert!(
            pending.description.contains("depend"),
            "confirm description must include a dependents warning: {:?}",
            pending.description
        );
    }

    #[test]
    fn forget_without_dependents_omits_warning() {
        // spec: TUI-52 - forgetting an item with no dependents uses the plain
        // uninstall prompt with no warning text.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot()); // skill:review has no dependents
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)))
            .expect("installed item must be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");
        assert!(
            !pending.description.contains("depend"),
            "no-dependent forget must not include a warning: {:?}",
            pending.description
        );
    }

    // --- H1/TUI-75: a hostile item key must never reach a rendered confirm
    // description, but its RAW form must still drive the queued action. ---

    /// A key carrying an ANSI cursor-reposition escape and a `\x1b]52;` OSC 52
    /// clipboard-write introducer, exactly the exploit named in the H1 threat
    /// model: an unmanaged lobe directory name is read straight off the
    /// filesystem with NO validation gate equivalent to DSC-96's catalog-scan
    /// rejection. Every assertion below checks BOTH halves: the rendered
    /// description must carry none of this payload, and the queued
    /// `ActionKind` must still carry it byte-for-byte (sanitizing the identity
    /// field would break dispatch, and could collapse two distinct hostile
    /// names into one -- its own vulnerability).
    const HOSTILE_NAME: &str = "notes\x1b[1A\x1b[2K\x1b]52;c;evil\x07(a managed symlink)";

    #[test]
    fn unmanaged_forget_description_sanitizes_hostile_key_but_action_keeps_raw() {
        // spec: TUI-75 - the exact scenario the H1 finding names: a third-party
        // skill pack unzipped into a lobe directory carries an escape-laden
        // name, and the unmanaged-forget confirm must not repaint over its own
        // disclosure or exfiltrate via OSC 52 while displaying it.
        let hostile_key = format!("skill:{HOSTILE_NAME}");
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.unmanaged = vec![crate::tui::data::SnapshotUnmanaged {
            key: hostile_key.clone(),
            display_key: crate::sanitize::strip_ansi(&hostile_key),
            name: HOSTILE_NAME.to_string(),
            kind: ItemKind::Skill,
            paths: vec![std::path::PathBuf::from("/lobe/skills/hostile")],
        }];
        app.apply_snapshot(snap);
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::UnmanagedItem(_)))
            .expect("unmanaged item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");

        // Half 1: the rendered description carries no raw ESC or OSC-52 byte.
        assert!(
            !pending.description.contains('\x1b'),
            "confirm description must not contain a raw ESC byte: {:?}",
            pending.description
        );
        assert!(
            !pending.description.contains("\x1b]52"),
            "confirm description must not contain an OSC 52 introducer: {:?}",
            pending.description
        );

        // Half 2: the queued action's item_key is BYTE-IDENTICAL to the raw
        // hostile key -- dispatch (commands::forget) must resolve the exact
        // item, not a sanitized lookalike.
        match &pending.kind {
            ActionKind::Forget { item_key } => {
                assert_eq!(
                    item_key, &hostile_key,
                    "the queued Forget action must carry the RAW key unchanged"
                );
            }
            other => panic!("expected ActionKind::Forget, got {other:?}"),
        }
    }

    #[test]
    fn install_description_sanitizes_hostile_key_but_action_keeps_raw() {
        // spec: TUI-75 - the AvailableItem "Install ... from ...?" confirm
        // (app.rs:771 in the H1 finding) is the same pattern for a catalog item.
        let hostile_key = format!("skill:{HOSTILE_NAME}");
        let mut snap = make_snapshot();
        snap.available.push(crate::tui::data::SnapshotAvailable {
            key: hostile_key.clone(),
            display_key: crate::sanitize::strip_ansi(&hostile_key),
            name: HOSTILE_NAME.to_string(),
            source: "local/agents".to_string(),
            kind: ItemKind::Skill,
            description: None,
            path: std::path::PathBuf::from("/fake/hostile"),
            deps: vec![],
        });
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snap);
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.key == hostile_key))
            .expect("hostile available item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionLearn);
        let pending = app
            .pending_action
            .as_ref()
            .expect("learn must set a pending action");

        assert!(
            !pending.description.contains('\x1b'),
            "confirm description must not contain a raw ESC byte: {:?}",
            pending.description
        );
        match &pending.kind {
            ActionKind::Learn { item_key, .. } => {
                assert_eq!(
                    item_key, &hostile_key,
                    "the queued Learn action must carry the RAW key unchanged"
                );
            }
            other => panic!("expected ActionKind::Learn, got {other:?}"),
        }
    }

    #[test]
    fn dependents_list_sanitizes_hostile_dependent_key() {
        // spec: TUI-75 TUI-52 - the dependents list (app.rs:778-788 in the H1
        // finding) joins OTHER installed items' keys into the confirm
        // description; a hostile dependent name must be sanitized there too.
        let hostile_key = "skill:evil\x1b[31mdo\x1b[0m";
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.installed.push(SnapshotInstalled {
            key: hostile_key.to_string(),
            display_key: crate::sanitize::strip_ansi(hostile_key),
            name: "evildo".to_string(),
            source: "local/agents".to_string(),
            kind: ItemKind::Skill,
            commit: "def67890".to_string(),
            description: None,
            deps: vec!["skill:review".to_string()],
            stale: false,
            path: None,
            recorded_hash: String::new(),
            ignore: vec![],
            profiles: vec![],
            explicit: false,
        });
        app.apply_snapshot(snap);
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(i) if i.key == "skill:review"))
            .expect("skill:review must be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionForget);
        let pending = app
            .pending_action
            .as_ref()
            .expect("forget must set a pending action");

        assert!(
            !pending.description.contains('\x1b'),
            "dependents list must not contain a raw ESC byte: {:?}",
            pending.description
        );
        assert!(
            pending.description.contains("evildo"),
            "the sanitized dependent name must still be visible: {:?}",
            pending.description
        );
    }

    #[test]
    fn destructive_unmeld_forget_is_gated_by_confirmation() {
        // spec: TUI-24 - a destructive Unmeld{forget:true} is only handed to the
        // executor by take_pending_action (the confirm step). Until confirmed it
        // sits as a pending action and does not run.
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(
            ActionKind::Unmeld {
                name: "local/x".to_string(),
                forget: true,
            },
            "Unmeld local/x --forget?".to_string(),
        ));
        app.modal_visible = true;
        // No confirmation yet: the action is still pending (not executed).
        assert!(
            app.pending_action.is_some(),
            "destructive action waits for confirm"
        );
        // Confirm: take_pending_action yields it (the executor then runs it).
        let taken = app
            .take_pending_action()
            .expect("confirm yields the action");
        assert!(
            matches!(taken.kind, ActionKind::Unmeld { forget: true, .. }),
            "the destructive forget flag must survive through confirmation"
        );
        assert!(
            app.mutating,
            "mutating flag is set once the action is taken"
        );
    }

    #[test]
    fn quit_intent_sets_quit_flag() {
        // spec: TUI-41
        let mut app = App::new(String::new(), None, None);
        assert!(!app.should_quit());
        app.apply_intent(Intent::Quit);
        assert!(app.should_quit());
    }

    #[test]
    fn learn_on_a_source_node_installs_all_from_that_source() {
        // spec: TUI-20 - pressing install (`i`) on a Source node queues a glob
        // learn of the whole source (`<source>#*`), so the user need not select
        // each item. The glob flows through the same confirm/closure path and
        // `learn` skips anything already installed.
        let mut app = App::new(String::new(), None, None);
        app.visible = vec![FlatNode {
            id: "s".into(),
            label: "agents".into(),
            depth: 1,
            expandable: true,
            expanded: false,
            node: TreeNode::Source(crate::tui::tree::SourceInfo {
                name: "local/agents".into(),
                installed: false,
            }),
        }];
        app.selected = 0;
        app.apply_intent(Intent::ActionLearn);
        assert_eq!(
            app.pending_learn_ref.as_deref(),
            Some("local/agents#*"),
            "a Source install must queue the whole-source glob"
        );
        match &app.pending_action.as_ref().expect("a pending Learn").kind {
            ActionKind::Learn { item_key, source } => {
                assert_eq!(item_key, "*");
                assert_eq!(source, "local/agents");
            }
            other => panic!("expected Learn, got {other:?}"),
        }
        assert!(app.modal_visible, "the confirm modal opens");
    }

    #[test]
    fn learn_on_the_available_group_installs_everything() {
        // spec: TUI-20 - installing on the Available group queues a learn of every
        // available item (`*`), with no single source.
        let mut app = App::new(String::new(), None, None);
        app.visible = vec![FlatNode {
            id: "avail".into(),
            label: "Available".into(),
            depth: 0,
            expandable: true,
            expanded: true,
            node: TreeNode::AvailableGroup,
        }];
        app.selected = 0;
        app.apply_intent(Intent::ActionLearn);
        assert_eq!(app.pending_learn_ref.as_deref(), Some("*"));
        match &app.pending_action.as_ref().expect("a pending Learn").kind {
            ActionKind::Learn { item_key, source } => {
                assert_eq!(item_key, "*");
                assert!(source.is_empty(), "a group install has no single source");
            }
            other => panic!("expected Learn, got {other:?}"),
        }
    }

    #[test]
    fn set_error_clears_status_and_resets_mutating() {
        // spec: TUI-24
        let mut app = App::new(String::new(), None, None);
        app.mutating = true;
        app.status = Some("Working...".to_string());
        app.set_error("something went wrong".to_string());
        assert_eq!(app.error, Some("something went wrong".to_string()));
        assert!(app.status.is_none());
        assert!(!app.mutating);
    }

    #[test]
    fn kind_filter_is_seeded_from_cli() {
        // spec: TUI-2
        let app = App::new(String::new(), Some(ItemKind::Rule), None);
        assert_eq!(app.kind_filter, Some(ItemKind::Rule));
    }

    #[test]
    fn search_char_appends_when_search_focused() {
        // spec: TUI-14
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search_focused = true;
        app.apply_intent(Intent::SearchChar('r'));
        app.apply_intent(Intent::SearchChar('e'));
        assert_eq!(app.search, "re");
    }

    #[test]
    fn search_backspace_removes_last_char() {
        // spec: TUI-14
        let mut app = App::new("rev".to_string(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search_focused = true;
        app.apply_intent(Intent::SearchBackspace);
        assert_eq!(app.search, "re");
    }

    #[test]
    fn search_clear_resets_search_string() {
        // spec: TUI-14
        let mut app = App::new("something".to_string(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search_focused = true;
        app.apply_intent(Intent::SearchClear);
        assert_eq!(app.search, "");
        assert!(!app.search_focused);
    }

    // --- TUI-69: Esc on a settled (unfocused) filter is a two-step clear ---

    #[test]
    fn esc_on_settled_filter_arms_instead_of_clearing_immediately() {
        // spec: TUI-69 - a settled filter (non-empty, NOT focused: the user
        // already Tab/Enter-submitted it) survives the first Esc in normal
        // mode; it only arms a pending clear and surfaces a status hint.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search = "rev".to_string();
        app.search_focused = false; // settled, not actively typing
        app.apply_intent(Intent::SearchClear);
        assert_eq!(
            app.search, "rev",
            "the first Esc must NOT clear a settled filter"
        );
        assert!(
            app.search_clear_armed,
            "the first Esc on a settled filter must arm the clear"
        );
        assert!(
            app.status.as_deref().unwrap_or("").contains("Esc again"),
            "a hint must explain the second Esc is needed: {:?}",
            app.status
        );
    }

    #[test]
    fn second_esc_on_settled_filter_clears_it() {
        // spec: TUI-69 - a second CONSECUTIVE Esc (no other intent in between)
        // clears the armed filter.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search = "rev".to_string();
        app.search_focused = false;
        app.apply_intent(Intent::SearchClear); // arms
        app.apply_intent(Intent::SearchClear); // clears
        assert_eq!(app.search, "", "the second Esc must clear the filter");
        assert!(!app.search_clear_armed, "the arm must reset after clearing");
    }

    #[test]
    fn any_other_intent_disarms_the_pending_settled_filter_clear() {
        // spec: TUI-69 - an intent other than SearchClear in between (e.g.
        // moving the selection) disarms the pending clear, so a LATER,
        // unrelated Esc does not unexpectedly wipe the filter on its "second"
        // press when the two presses were not actually consecutive.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search = "rev".to_string();
        app.search_focused = false;
        app.apply_intent(Intent::SearchClear); // arms
        assert!(app.search_clear_armed);
        app.apply_intent(Intent::MoveDown); // unrelated intent: disarms
        assert!(
            !app.search_clear_armed,
            "a non-SearchClear intent must disarm the pending clear"
        );
        app.apply_intent(Intent::SearchClear); // this is now a FIRST press again
        assert_eq!(
            app.search, "rev",
            "the filter must survive: the arm was reset, so this is a fresh first Esc"
        );
    }

    #[test]
    fn esc_while_search_focused_still_clears_immediately() {
        // spec: TUI-69 - the two-step confirm is only for a SETTLED (unfocused)
        // filter. While actively typing in the search box, Esc still clears
        // and unfocuses in one press (the pre-existing, expected "bail out of
        // search entry" behavior) -- this is search_clear_resets_search_string
        // above, restated here to pin the contrast explicitly against TUI-69.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search = "rev".to_string();
        app.search_focused = true;
        app.apply_intent(Intent::SearchClear);
        assert_eq!(app.search, "", "focused Esc clears immediately");
        assert!(!app.search_clear_armed);
    }

    #[test]
    fn esc_with_no_active_filter_is_a_no_op_not_armed() {
        // spec: TUI-69 - Esc with an empty filter (nothing to clear) must not
        // arm anything or show the hint.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.search_focused = false;
        assert!(app.search.is_empty());
        app.apply_intent(Intent::SearchClear);
        assert!(!app.search_clear_armed);
        assert!(app.status.is_none());
    }

    // --- TUI-30: spec-input / preview flow ---

    #[test]
    fn action_meld_activates_spec_input() {
        // spec: TUI-30 - pressing `m` opens the spec-input box.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        app.apply_intent(Intent::ActionMeld);
        assert!(
            app.spec_input_active,
            "ActionMeld should activate spec input"
        );
        assert!(
            app.spec_input_text.is_empty(),
            "spec input text should be empty initially"
        );
    }

    #[test]
    fn spec_input_char_appends_when_active() {
        // spec: TUI-30 - characters are routed to the spec-input buffer.
        let mut app = App::new(String::new(), None, None);
        app.spec_input_active = true;
        app.apply_intent(Intent::SpecInputChar('g'));
        app.apply_intent(Intent::SpecInputChar('h'));
        assert_eq!(app.spec_input_text, "gh");
    }

    #[test]
    fn spec_input_char_ignored_when_not_active() {
        // spec: TUI-30 - SpecInputChar is a no-op when not in input mode.
        let mut app = App::new(String::new(), None, None);
        app.spec_input_active = false;
        app.apply_intent(Intent::SpecInputChar('x'));
        assert_eq!(app.spec_input_text, "");
    }

    #[test]
    fn spec_input_backspace_removes_last_char() {
        // spec: TUI-30
        let mut app = App::new(String::new(), None, None);
        app.spec_input_active = true;
        app.spec_input_text = "gh".to_string();
        app.apply_intent(Intent::SpecInputBackspace);
        assert_eq!(app.spec_input_text, "g");
    }

    #[test]
    fn cancel_while_spec_input_active_clears_input() {
        // spec: TUI-30 - Esc/CancelAction during spec-input cancels without setting a pending action.
        let mut app = App::new(String::new(), None, None);
        app.spec_input_active = true;
        app.spec_input_text = "some/repo".to_string();
        app.apply_intent(Intent::CancelAction);
        assert!(
            !app.spec_input_active,
            "spec input should be inactive after cancel"
        );
        assert!(
            app.spec_input_text.is_empty(),
            "spec input text should be cleared on cancel"
        );
        assert!(
            app.pending_action.is_none(),
            "no action should be pending after cancel"
        );
    }

    #[test]
    fn preview_ready_sets_meld_pending_action_and_modal() {
        // spec: TUI-30 - PreviewReady intent opens the confirm modal for a Meld action.
        let mut app = App::new(String::new(), None, None);
        app.spec_input_active = true;
        app.spec_input_text = "github.com/a/repo".to_string();
        app.apply_intent(Intent::PreviewReady {
            spec: "github.com/a/repo".to_string(),
            name: "repo (2 items)".to_string(),
        });
        assert!(
            !app.spec_input_active,
            "spec input should be inactive after preview ready"
        );
        assert!(
            app.modal_visible,
            "confirm modal should be visible after preview ready"
        );
        let action = app
            .pending_action
            .as_ref()
            .expect("pending action should be set");
        assert!(
            matches!(&action.kind, ActionKind::Meld { args } if args.repo.as_deref() == Some("github.com/a/repo")),
            "pending action should be Meld with the submitted spec"
        );
    }

    #[test]
    fn preview_error_clears_input_and_sets_error_inline() {
        // spec: TUI-30 TUI-24 - preview errors are surfaced inline, not to stderr.
        let mut app = App::new(String::new(), None, None);
        app.spec_input_active = true;
        app.spec_input_text = "bad/spec".to_string();
        app.apply_intent(Intent::PreviewError {
            message: "git clone failed".to_string(),
        });
        assert!(
            !app.spec_input_active,
            "spec input should be inactive after preview error"
        );
        assert!(
            app.active_preview.is_none(),
            "no preview should remain after error"
        );
        assert_eq!(
            app.error.as_deref(),
            Some("git clone failed"),
            "error should be surfaced inline"
        );
        assert!(
            app.pending_action.is_none(),
            "no action should be pending after error"
        );
    }

    #[test]
    fn cancel_action_drops_active_preview() {
        // spec: TUI-30 - declining (CancelAction while modal is visible) discards the preview
        // (active_preview = None -> SourcePreview::drop -> temp dir removed).
        let mut app = App::new(String::new(), None, None);
        // Simulate a live preview (SourcePreview::Drop removes temp dir, but since
        // we can't create a real temp clone in a unit test we just check state).
        app.pending_action = Some(PendingAction::new(
            ActionKind::meld("some/repo"),
            "Meld some/repo?".to_string(),
        ));
        app.modal_visible = true;
        // Set a dummy (no-op) active_preview indication - can't construct SourcePreview
        // directly in a unit test, so we just verify the field gets cleared.
        app.apply_intent(Intent::CancelAction);
        assert!(
            app.active_preview.is_none(),
            "active_preview must be cleared on decline"
        );
        assert!(
            app.pending_action.is_none(),
            "pending action must be cleared on decline"
        );
        assert!(!app.modal_visible);
    }

    // --- TUI-31: suggested sources in the Available tree ---

    #[test]
    fn expand_on_suggested_source_sets_pending_preview_spec() {
        // spec: TUI-31 - expanding a SuggestedSource node queues a preview request.
        use crate::tui::tree::TreeNode;
        let mut app = App::new(String::new(), None, None);

        // Build a snapshot with no items but inject a suggestion manually.
        let mut snap = make_snapshot();
        snap.suggestions = vec![crate::tui::preview::RegistrySuggestion {
            spec: "/tmp/some-repo".to_string(),
            name: "some-repo".to_string(),
            url: "/tmp/some-repo".to_string(),
            alias: None,
        }];
        app.apply_snapshot(snap);

        // Find the SuggestedSource node in visible.
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::SuggestedSource(s) if s.name == "some-repo"));
        if let Some(idx) = idx {
            app.selected = idx;
            app.apply_intent(Intent::Expand);
            assert_eq!(
                app.pending_preview_spec.as_deref(),
                Some("/tmp/some-repo"),
                "expanding a SuggestedSource should queue a preview request"
            );
        } else {
            // If the node is not visible (e.g. it's filtered), the test is inconclusive.
            // Build the tree manually to verify the suggestion node is built.
            let nodes = crate::tui::tree::build_tree(
                app.last_snapshot.as_ref().unwrap(),
                "",
                None,
                None,
                false,
                false,
            );
            let flat = crate::tui::tree::flatten_tree(
                &nodes,
                &std::collections::HashSet::new(),
                &std::collections::HashSet::new(),
            );
            let has_sug = flat
                .iter()
                .any(|n| matches!(&n.node, TreeNode::SuggestedSource(s) if s.name == "some-repo"));
            assert!(
                has_sug,
                "SuggestedSource node should appear in the Available tree: {:?}",
                flat.iter().map(|n| &n.label).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn suggestion_node_appears_in_available_tree() {
        // spec: TUI-31 - RegistrySuggestion from snapshot is shown as a SuggestedSource
        // node in the Available group.
        use crate::tui::tree::{TreeNode, build_tree, flatten_tree};
        use std::collections::HashSet;

        let mut snap = make_snapshot();
        snap.suggestions = vec![crate::tui::preview::RegistrySuggestion {
            spec: "github.com/owner/suggested".to_string(),
            name: "suggested".to_string(),
            url: "https://github.com/owner/suggested".to_string(),
            alias: None,
        }];

        let nodes = build_tree(&snap, "", None, None, false, false);
        let flat = flatten_tree(&nodes, &HashSet::new(), &HashSet::new());

        let has_sug = flat
            .iter()
            .any(|n| matches!(&n.node, TreeNode::SuggestedSource(s) if s.name == "suggested"));
        assert!(
            has_sug,
            "SuggestedSource should appear in Available tree: {:?}",
            flat.iter().map(|n| &n.label).collect::<Vec<_>>()
        );
    }

    // --- TUI-63: upgrade confirm shows the pending set + stale indicator ---

    #[test]
    fn action_upgrade_with_stale_items_lists_them_in_the_confirm() {
        // spec: TUI-63 - M2: the confirm modal must name the items an upgrade
        // would touch (source-qualified), not just "Upgrade all pending items?".
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.installed[0].stale = true; // skill:review / local/agents
        app.apply_snapshot(snap);

        app.apply_intent(Intent::ActionUpgrade);
        let desc = app
            .pending_action
            .as_ref()
            .expect("ActionUpgrade must arm a pending confirm")
            .description
            .clone();
        assert!(
            desc.contains("skill:review"),
            "confirm must name the stale item's key: {desc:?}"
        );
        assert!(
            desc.contains("local/agents"),
            "confirm must name the stale item's source: {desc:?}"
        );
        // spec: TUI-73 - the confirm stashes the exact key(s) it listed onto
        // the pending action, so the apply can be scoped to precisely that set.
        assert_eq!(
            app.pending_action.as_ref().unwrap().upgrade_keys,
            vec!["skill:review".to_string()],
            "the confirmed key set must name exactly the stale item shown"
        );
    }

    #[test]
    fn action_upgrade_with_nothing_stale_says_so_instead_of_listing() {
        // spec: TUI-63 TUI-73 - when nothing is out of date, the confirm must
        // say so rather than silently listing nothing (which would look
        // identical to the old blind "Upgrade all pending items?" prompt), AND
        // must qualify that against the last sync/poll: `u` itself never
        // fetches (a `no_sync` upgrade, TUI-73), so a bare "nothing is out of
        // date" would misleadingly read as "you are current" even when
        // upstream has moved and the user has not pressed `s` yet.
        let mut app = App::new(String::new(), None, None);
        let snap = make_snapshot(); // no item marked stale
        app.apply_snapshot(snap);

        app.apply_intent(Intent::ActionUpgrade);
        let desc = app
            .pending_action
            .as_ref()
            .expect("ActionUpgrade must arm a pending confirm even with nothing stale")
            .description
            .clone();
        assert!(
            desc.to_lowercase().contains("nothing is out of date"),
            "confirm must say nothing is out of date: {desc:?}"
        );
        assert!(
            desc.to_lowercase().contains("since the last sync"),
            "confirm must qualify against the last sync/poll, not imply full \
             currency: {desc:?}"
        );
        assert!(
            desc.contains("`s`"),
            "confirm must name the sync remedy key: {desc:?}"
        );
        // spec: TUI-73 - nothing confirmed means nothing to scope the apply to.
        assert!(
            app.pending_action.as_ref().unwrap().upgrade_keys.is_empty(),
            "no stale items means the confirmed key set must be empty"
        );
    }

    /// A temp base dir + `Paths` pointed at it, mirroring the sibling helper in
    /// `data.rs`'s own test module (each TUI test file keeps its own copy
    /// rather than sharing one across files).
    fn upgrade_temp_paths() -> (crate::paths::Paths, std::path::PathBuf) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("mind-tui-app-upgrade-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let paths = crate::paths::Paths::new(base.join("mind"), base.join("claude"));
        (paths, base)
    }

    fn upgrade_init_git_repo(dir: &std::path::Path) {
        use std::process::Command;
        let run = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git");
        };
        run(&["-c", "init.defaultBranch=main", "init", "-q"]);
        run(&["config", "user.email", "t@t"]);
        run(&["config", "user.name", "t"]);
    }

    #[test]
    fn initiate_upgrade_recomputes_authoritatively_bypassing_a_poisoned_memo() {
        // spec: TUI-72 TUI-74 - the entire point of the fix: the TUI-72 memo is
        // display-only and may lag, but the `u` keypress must NOT read the
        // last poll snapshot's `stale` flag verbatim. It recomputes via
        // `hash_path` directly against `SnapshotInstalled::path`/`recorded_hash`
        // (M10: carried on the snapshot itself, not a side index), so an item
        // whose poll snapshot predates a real edit still shows up in the
        // confirm list and its key is still stashed for the apply -- closing
        // the usability corner where a stale snapshot would otherwise hide an
        // out-of-date item from the TUI entirely.
        //
        // This reuses the PRE-EDIT snapshot (`snap0`) directly rather than
        // poisoning `data::HASH_MEMO` and reloading -- the load/reload pattern
        // is racy (`HASH_MEMO` is one `static` shared by every concurrently
        // running test, and any of them reaching `load_inner` prunes the memo
        // to ITS OWN catalog's paths, dropping this test's entry before the
        // reload observes it). Editing the source file AFTER `snap0` is
        // already loaded reproduces the exact same "poll snapshot says clean,
        // real content differs" condition without touching the memo at all:
        // `snap0`'s own `path`/`recorded_hash` (set at load time, unaffected by
        // a later on-disk edit) are exactly what `is_actually_stale` reads.
        use std::process::Command;

        let (paths, base) = upgrade_temp_paths();
        crate::paths::mkdir_p(&paths.mind_home).unwrap();
        crate::config::Config {
            lobes: vec![crate::config::LobeEntry::bare(
                paths.claude_home.to_str().unwrap(),
            )],
            ..Default::default()
        }
        .save(&paths)
        .unwrap();

        let src = base.join("poisoned-memo-source");
        std::fs::create_dir_all(src.join("skills/review")).unwrap();
        let item_path = src.join("skills/review");
        std::fs::write(
            item_path.join("SKILL.md"),
            "---\ndescription: review skill\n---\n# review\noriginal content\n",
        )
        .unwrap();
        upgrade_init_git_repo(&src);
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&src)
                .output()
                .expect("git");
        };
        git(&["add", "-A"]);
        git(&["commit", "-qm", "initial"]);

        crate::commands::meld(
            &paths,
            src.to_str().unwrap(),
            None,
            vec![],
            vec![],
            false,
            crate::commands::PinRequest::None,
            None,
            crate::hook::Accept::default(),
            None,
        )
        .expect("meld");
        crate::commands::learn(
            &paths,
            "skill:review",
            false,
            crate::commands::InstallFlow {
                yes: true,
                clobber: crate::commands::Clobber::Force,
                accept: crate::hook::Accept::ALL,
            },
        )
        .expect("learn");

        // A prime load: not stale yet. Its `path`/`recorded_hash` (M10) are
        // exactly what `is_actually_stale` will later read.
        let snap0 = crate::tui::data::load(&paths).expect("prime load");
        assert!(
            !snap0.installed[0].stale,
            "freshly installed item must not be stale before the edit"
        );
        assert!(
            snap0.installed[0].path.is_some(),
            "the prime load must resolve the item's live catalog path"
        );

        // Real content edit AFTER snap0 was already loaded: the snapshot in
        // hand is now stale-but-doesn't-know-it, exactly like a poll snapshot
        // that predates a since-happened edit.
        std::fs::write(
            item_path.join("SKILL.md"),
            "---\ndescription: review skill\n---\n# review\nEDITED content\n",
        )
        .unwrap();

        // Now the actual TUI flow: apply the (now-stale-but-unaware) snapshot
        // and press `u`.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snap0);
        app.apply_intent(Intent::ActionUpgrade);

        let pending = app
            .pending_action
            .as_ref()
            .expect("ActionUpgrade must arm a pending confirm");
        assert!(
            pending.description.contains("skill:review"),
            "the authoritative recompute must surface the item in the confirm \
             list even though the applied snapshot's `stale` flag was false: {:?}",
            pending.description
        );
        assert_eq!(
            pending.upgrade_keys,
            vec!["skill:review".to_string()],
            "the item's key must be stashed for the apply too, not just shown \
             in the description"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn is_actually_stale_does_not_report_permanent_drift_for_a_root_path_item() {
        // spec: TUI-74 IGN-10 - H1: `is_actually_stale`'s authoritative recompute
        // used to call `hash::hash_path` (an EMPTY ignore set, not even the
        // IGN-2 built-ins) and compare it against `recorded_hash`, which was
        // computed with the item's real effective ignore set applied
        // (`CatalogItem::content_hash`). Any item with declared ignores, and
        // every `path = "."` item (the case IGN-10 exists for: a top-level
        // `SKILL.md` shipped at the repo root, so the item's tree includes
        // `.git/`), would then NEVER match and would be reported pending in the
        // upgrade confirm modal forever, even immediately after a fresh
        // install with no real edit. This pins the fix: `is_actually_stale`
        // must build its comparison hash with `it.ignore` (carried on the
        // snapshot from the same load pass, TUI-74), not an empty set.
        use std::process::Command;

        let (paths, base) = upgrade_temp_paths();
        crate::paths::mkdir_p(&paths.mind_home).unwrap();
        crate::config::Config {
            lobes: vec![crate::config::LobeEntry::bare(
                paths.claude_home.to_str().unwrap(),
            )],
            ..Default::default()
        }
        .save(&paths)
        .unwrap();

        // A source whose single skill IS the repo root (mirrors
        // tests/cli/ignore.rs's `root_skill_sandbox`): `.git/` is part of the
        // item's tree, and the built-in ignore set (IGN-2) is what keeps it
        // out of both the store copy and the recorded hash.
        let src = base.join("root-skill-source");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("SKILL.md"),
            "---\ndescription: A skill at the repo root\n---\n# root-skill\n",
        )
        .unwrap();
        std::fs::write(
            src.join("mind.toml"),
            "[[items]]\nkind = \"skill\"\nname = \"root-skill\"\npath = \".\"\n",
        )
        .unwrap();
        upgrade_init_git_repo(&src);
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&src)
                .output()
                .expect("git");
        };
        git(&["add", "-A"]);
        git(&["commit", "-qm", "initial"]);

        crate::commands::meld(
            &paths,
            src.to_str().unwrap(),
            None,
            vec![],
            vec![],
            false,
            crate::commands::PinRequest::None,
            None,
            crate::hook::Accept::default(),
            None,
        )
        .expect("meld");
        crate::commands::learn(
            &paths,
            "skill:root-skill",
            false,
            crate::commands::InstallFlow {
                yes: true,
                clobber: crate::commands::Clobber::Force,
                accept: crate::hook::Accept::ALL,
            },
        )
        .expect("learn");

        let snap = crate::tui::data::load(&paths).expect("load");
        assert_eq!(snap.installed.len(), 1, "one installed item");
        assert!(
            !snap.installed[0].stale,
            "a fresh install of a root-path item must not be stale per the poll snapshot"
        );
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snap);
        app.apply_intent(Intent::ActionUpgrade);

        let desc = app
            .pending_action
            .as_ref()
            .expect("ActionUpgrade must arm a pending confirm")
            .description
            .clone();
        assert!(
            desc.to_lowercase().contains("nothing is out of date"),
            "the authoritative recompute must NOT report the root-path item as \
             pending forever (H1): {desc:?}"
        );
        assert!(
            app.pending_action.as_ref().unwrap().upgrade_keys.is_empty(),
            "no item should be confirmed for upgrade when nothing has drifted"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn pending_upgrade_items_empty_without_a_snapshot() {
        // spec: TUI-63 TUI-72 - before any snapshot has loaded,
        // recompute_stale_items must return empty rather than panicking on
        // last_snapshot being None.
        let app = App::new(String::new(), None, None);
        assert!(app.recompute_stale_items().is_empty());
    }

    // --- TUI-64: `?` keymap help overlay ---

    #[test]
    fn toggle_help_intent_flips_help_visible() {
        // spec: TUI-64 - ToggleHelp opens the overlay when closed and closes it
        // when open, so the same key both opens and (if reachable) toggles it.
        let mut app = App::new(String::new(), None, None);
        assert!(!app.help_visible, "help overlay starts closed");
        app.apply_intent(Intent::ToggleHelp);
        assert!(
            app.help_visible,
            "ToggleHelp must open the overlay from closed"
        );
        app.apply_intent(Intent::ToggleHelp);
        assert!(
            !app.help_visible,
            "a second ToggleHelp must close the overlay again"
        );
    }

    // --- TUI-23: lobe management state transitions ---

    #[test]
    fn action_lobes_opens_lobes_modal() {
        // spec: TUI-23 CLI-111 - pressing the lobes key opens the lobes modal,
        // making the current list of configured lobes visible.
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.lobes = vec!["/home/user/.custom-ai".to_string()];
        app.apply_snapshot(snap);
        assert!(!app.lobes_modal_visible, "modal should be closed initially");
        app.apply_intent(Intent::ActionLobes);
        assert!(
            app.lobes_modal_visible,
            "ActionLobes must open the lobes modal"
        );
        assert_eq!(app.lobes, vec!["/home/user/.custom-ai"]);
    }

    #[test]
    fn apply_snapshot_syncs_lobes_list() {
        // spec: TUI-23 CLI-111 - the lobes list in App tracks the snapshot's lobes
        // field so the modal always shows the current configured homes.
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.lobes = vec!["~/.claude".to_string(), "~/.other".to_string()];
        app.apply_snapshot(snap);
        assert_eq!(app.lobes, vec!["~/.claude", "~/.other"]);

        // A subsequent snapshot with a different list replaces it.
        let mut snap2 = make_snapshot();
        snap2.lobes = vec!["~/.claude".to_string()];
        app.apply_snapshot(snap2);
        assert_eq!(app.lobes, vec!["~/.claude"]);
    }

    #[test]
    fn action_lobe_add_activates_input_when_modal_open() {
        // spec: TUI-23 CLI-112 - ActionLobeAdd opens the path-input box when the
        // lobes modal is open.
        let mut app = App::new(String::new(), None, None);
        app.lobes_modal_visible = true;
        assert!(!app.lobe_input_active);
        app.apply_intent(Intent::ActionLobeAdd);
        assert!(
            app.lobe_input_active,
            "ActionLobeAdd must activate lobe-path input"
        );
        assert!(app.lobe_input_text.is_empty(), "input text starts empty");
    }

    #[test]
    fn action_lobe_add_noop_when_modal_closed() {
        // spec: TUI-23 - ActionLobeAdd is a no-op when the lobes modal is not open.
        let mut app = App::new(String::new(), None, None);
        app.lobes_modal_visible = false;
        app.apply_intent(Intent::ActionLobeAdd);
        assert!(
            !app.lobe_input_active,
            "ActionLobeAdd must not activate input when modal is closed"
        );
    }

    #[test]
    fn lobe_input_char_appends_when_active() {
        // spec: TUI-23 CLI-112 - characters are routed to the lobe-input buffer.
        let mut app = App::new(String::new(), None, None);
        app.lobe_input_active = true;
        app.apply_intent(Intent::LobeInputChar('/'));
        app.apply_intent(Intent::LobeInputChar('h'));
        app.apply_intent(Intent::LobeInputChar('o'));
        assert_eq!(app.lobe_input_text, "/ho");
    }

    #[test]
    fn lobe_input_backspace_removes_last_char() {
        // spec: TUI-23 CLI-112
        let mut app = App::new(String::new(), None, None);
        app.lobe_input_active = true;
        app.lobe_input_text = "/home/me".to_string();
        app.apply_intent(Intent::LobeInputBackspace);
        assert_eq!(app.lobe_input_text, "/home/m");
    }

    #[test]
    fn submit_lobe_add_with_path_sets_pending_action_and_modal() {
        // spec: TUI-23 CLI-112 - submitting a non-empty lobe path creates a LobeAdd
        // pending action and shows the confirm modal (goes through TUI-24 gating).
        let mut app = App::new(String::new(), None, None);
        app.lobe_input_active = true;
        app.lobe_input_text = "~/.other-ai".to_string();
        app.submit_lobe_add();
        assert!(
            !app.lobe_input_active,
            "input should be inactive after submit"
        );
        assert!(
            app.lobe_input_text.is_empty(),
            "input text cleared after submit"
        );
        assert!(
            !app.lobes_modal_visible,
            "lobes modal closed to show confirm modal"
        );
        assert!(
            app.modal_visible,
            "confirm modal must be visible (TUI-24 gating)"
        );
        let action = app
            .pending_action
            .as_ref()
            .expect("pending action must be set");
        assert!(
            matches!(&action.kind, ActionKind::LobeAdd { path } if path == "~/.other-ai"),
            "pending action must be LobeAdd with the submitted path"
        );
    }

    #[test]
    fn submit_lobe_add_empty_path_cancels_back_to_lobes_modal() {
        // spec: TUI-23 CLI-112 - submitting an empty path is a no-op that returns
        // to the lobes list (does not create a pending action).
        let mut app = App::new(String::new(), None, None);
        app.lobe_input_active = true;
        app.lobe_input_text.clear();
        app.submit_lobe_add();
        assert!(!app.lobe_input_active);
        assert!(
            app.lobes_modal_visible,
            "empty submit returns to lobes modal"
        );
        assert!(app.pending_action.is_none(), "no action set on empty path");
    }

    #[test]
    fn action_lobe_remove_sets_pending_action_for_selected_lobe() {
        // spec: TUI-23 CLI-113 - ActionLobeRemove on a non-empty lobes list creates
        // a LobeRemove pending action for the currently selected lobe.
        let mut app = App::new(String::new(), None, None);
        app.lobes = vec!["~/.claude".to_string(), "~/.other".to_string()];
        app.lobes_selected = 1;
        app.lobes_modal_visible = true;
        app.apply_intent(Intent::ActionLobeRemove);
        assert!(
            !app.lobes_modal_visible,
            "lobes modal closes when confirm modal opens"
        );
        assert!(
            app.modal_visible,
            "confirm modal must be visible (TUI-24 gating)"
        );
        let action = app
            .pending_action
            .as_ref()
            .expect("pending action must be set");
        assert!(
            matches!(&action.kind, ActionKind::LobeRemove { path } if path == "~/.other"),
            "LobeRemove action must target the selected lobe"
        );
    }

    #[test]
    fn action_lobe_remove_noop_on_empty_list() {
        // spec: TUI-23 CLI-113 - ActionLobeRemove on an empty lobes list does nothing.
        let mut app = App::new(String::new(), None, None);
        app.lobes = vec![];
        app.lobes_modal_visible = true;
        app.apply_intent(Intent::ActionLobeRemove);
        assert!(
            app.pending_action.is_none(),
            "no action set when lobes list is empty"
        );
        assert!(
            app.lobes_modal_visible,
            "modal stays open when nothing to remove"
        );
    }

    #[test]
    fn cancel_while_lobe_input_returns_to_lobes_modal() {
        // spec: TUI-23 - Esc during lobe-path input cancels input and returns to
        // the lobes modal (not all the way back to the main view).
        let mut app = App::new(String::new(), None, None);
        app.lobe_input_active = true;
        app.lobe_input_text = "/partial".to_string();
        app.lobes_modal_visible = false; // simulating state during input
        app.apply_intent(Intent::CancelAction);
        assert!(
            !app.lobe_input_active,
            "input must be inactive after cancel"
        );
        assert!(
            app.lobe_input_text.is_empty(),
            "input text cleared on cancel"
        );
        assert!(
            app.lobes_modal_visible,
            "cancel during input returns to lobes modal"
        );
    }

    #[test]
    fn cancel_while_lobes_modal_open_closes_modal() {
        // spec: TUI-23 - Esc/n while the lobes modal is open (not in input mode)
        // closes the modal and returns to the main view.
        let mut app = App::new(String::new(), None, None);
        app.lobes_modal_visible = true;
        app.lobe_input_active = false;
        app.apply_intent(Intent::CancelAction);
        assert!(!app.lobes_modal_visible, "cancel closes the lobes modal");
    }

    #[test]
    fn lobe_remove_confirm_gate_does_not_execute_immediately() {
        // spec: TUI-23 TUI-24 - LobeRemove must be gated by the confirm modal;
        // it must not execute without an explicit y confirmation.
        let mut app = App::new(String::new(), None, None);
        app.lobes = vec!["~/.x".to_string()];
        app.lobes_selected = 0;
        app.lobes_modal_visible = true;
        app.apply_intent(Intent::ActionLobeRemove);
        // Action is now pending but NOT yet taken (not executed).
        assert!(
            app.pending_action.is_some(),
            "LobeRemove waits in pending_action"
        );
        // Confirming yields the action for execution.
        let taken = app
            .take_pending_action()
            .expect("confirm yields the action");
        assert!(
            matches!(taken.kind, ActionKind::LobeRemove { path } if path == "~/.x"),
            "the LobeRemove action must survive through confirmation"
        );
    }

    #[test]
    fn lobe_select_up_and_down_navigate_list() {
        // spec: TUI-23 - j/k (LobeSelectDown/Up) navigate the lobes list.
        let mut app = App::new(String::new(), None, None);
        app.lobes = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        app.lobes_selected = 1;
        app.apply_intent(Intent::LobeSelectUp);
        assert_eq!(app.lobes_selected, 0);
        app.apply_intent(Intent::LobeSelectUp); // already at top
        assert_eq!(app.lobes_selected, 0);
        app.apply_intent(Intent::LobeSelectDown);
        assert_eq!(app.lobes_selected, 1);
        app.apply_intent(Intent::LobeSelectDown);
        assert_eq!(app.lobes_selected, 2);
        app.apply_intent(Intent::LobeSelectDown); // already at bottom
        assert_eq!(app.lobes_selected, 2);
    }

    // --- TUI-53: namespace field in the source details dialog ---

    /// Build a snapshot for TUI-53 tests: one source with zero installed items
    /// and one available item, with an effective prefix recorded.
    fn snapshot_with_namespace(prefix: Option<&str>) -> Snapshot {
        let mut ns = std::collections::HashMap::new();
        ns.insert("local/agents".to_string(), prefix.map(|s| s.to_string()));
        Snapshot {
            installed: vec![],
            available: vec![SnapshotAvailable {
                key: "agent:dev".to_string(),
                display_key: "agent:dev".to_string(),
                name: "dev".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Agent,
                description: Some("Dev agent".to_string()),
                path: std::path::PathBuf::from("/fake/path"),
                deps: vec![],
            }],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: ns,
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        }
    }

    #[test]
    fn source_dialog_shows_namespace_editable_when_no_items_installed() {
        // spec: TUI-53 NS-1 NS-30 - when a source has no installed items, the
        // source details dialog must (a) show the effective namespace prefix in
        // its detail lines, and (b) offer a "Set namespace" action so the user
        // can edit it before installing.
        let mut app = App::new(String::new(), None, None);
        // Source has alias "jk" and no installed items.
        app.apply_snapshot(snapshot_with_namespace(Some("jk")));

        // Open the dialog for the source node.
        let src_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::Source(_)))
            .expect("source node must be visible");
        app.selected = src_idx;
        app.apply_intent(Intent::OpenDialog);

        let d = app.dialog.as_ref().expect("source dialog must open");

        // The detail must mention the namespace.
        let ns_line = d.detail.iter().find(|l| l.contains("namespace:"));
        assert!(
            ns_line.is_some(),
            "dialog detail must include a namespace: line: {:?}",
            d.detail
        );
        assert!(
            ns_line.unwrap().contains("jk"),
            "namespace: line must show the effective prefix 'jk': {:?}",
            ns_line
        );

        // No lock note when nothing is installed.
        assert!(
            !d.detail.iter().any(|l| l.contains("locked")),
            "no lock note when nothing is installed: {:?}",
            d.detail
        );

        // "Set namespace" action must be present (namespace is editable).
        assert!(
            d.actions
                .iter()
                .any(|a| matches!(&a.kind, ActionKind::SetNamespace { .. })),
            "dialog must offer a Set namespace action when no items are installed: {:?}",
            d.actions.iter().map(|a| &a.label).collect::<Vec<_>>()
        );
    }

    /// A source in an extra mind home names it in its details dialog; one in
    /// the default home does not.
    #[test]
    fn source_dialog_shows_an_extra_home() {
        // spec: HOME-13
        let open = |snap: Snapshot| {
            let mut app = App::new(String::new(), None, None);
            app.apply_snapshot(snap);
            app.selected = app
                .visible
                .iter()
                .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::Source(_)))
                .expect("source node must be visible");
            app.apply_intent(Intent::OpenDialog);
            app.dialog.expect("source dialog must open").detail
        };
        let detail = open(snapshot_with_namespace(None));
        assert!(!detail.iter().any(|l| l.starts_with("home:")), "{detail:?}");

        let mut snap = snapshot_with_namespace(None);
        snap.source_homes.insert(
            "local/agents".to_string(),
            std::path::PathBuf::from("/work/.mind"),
        );
        let detail = open(snap);
        assert!(
            detail.iter().any(|l| l == "home:      /work/.mind"),
            "{detail:?}"
        );
    }

    /// The meld input takes `--home` like `mind meld` (TUI-77).
    #[test]
    fn meld_line_takes_home() {
        // spec: HOME-13
        let args = parse_meld_line("owner/repo --home /work/.mind").unwrap();
        assert_eq!(args.home.as_deref(), Some("/work/.mind"));
    }

    #[test]
    fn source_dialog_shows_none_namespace_when_no_prefix_set() {
        // spec: TUI-53 NS-1 - when the source has no effective prefix, the
        // dialog must display "(none)" in the namespace: line and still offer
        // "Set namespace" (since nothing is installed).
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snapshot_with_namespace(None));

        let src_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::Source(_)))
            .expect("source node must be visible");
        app.selected = src_idx;
        app.apply_intent(Intent::OpenDialog);

        let d = app.dialog.as_ref().expect("source dialog must open");
        let ns_line = d.detail.iter().find(|l| l.contains("namespace:"));
        assert!(
            ns_line.is_some(),
            "dialog must include a namespace: line even when no prefix is set"
        );
        assert!(
            ns_line.unwrap().contains("(none)"),
            "namespace: line must show (none) when no prefix is set: {:?}",
            ns_line
        );

        // "Set namespace" must still be present (unlocked).
        assert!(
            d.actions
                .iter()
                .any(|a| matches!(&a.kind, ActionKind::SetNamespace { .. })),
            "Set namespace action must be offered even when prefix is (none)"
        );
    }

    #[test]
    fn source_dialog_shows_namespace_read_only_when_items_installed() {
        // spec: TUI-53 NS-30 CLI-161 - when a source has at least one installed item,
        // the namespace is shown read-only: the dialog detail includes a "locked" note,
        // and there is NO "Set namespace" action in the action list.
        let mut app = App::new(String::new(), None, None);
        // Source has alias "jk" AND installed items.
        let mut ns = std::collections::HashMap::new();
        ns.insert("local/agents".to_string(), Some("jk".to_string()));
        app.apply_snapshot(Snapshot {
            installed: vec![SnapshotInstalled {
                key: "agent:jk:dev".to_string(),
                display_key: "agent:jk:dev".to_string(),
                name: "jk:dev".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Agent,
                commit: "abc12345".to_string(),
                description: None,
                deps: vec![],
                stale: false,
                path: None,
                recorded_hash: String::new(),
                ignore: vec![],
                profiles: vec![],
                explicit: false,
            }],
            available: vec![],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: ns,
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        });

        let src_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::Source(_)))
            .expect("source node must be visible");
        app.selected = src_idx;
        app.apply_intent(Intent::OpenDialog);

        let d = app.dialog.as_ref().expect("source dialog must open");

        // Namespace line must be present.
        let ns_line = d.detail.iter().find(|l| l.contains("namespace:"));
        assert!(
            ns_line.is_some(),
            "dialog detail must include a namespace: line even when locked"
        );
        assert!(
            ns_line.unwrap().contains("jk"),
            "namespace: line must show current prefix: {:?}",
            ns_line
        );

        // A lock note must appear in the detail (NS-30, CLI-161).
        assert!(
            d.detail.iter().any(|l| l.contains("locked")),
            "dialog detail must include a lock note when items are installed: {:?}",
            d.detail
        );

        // "Set namespace" must NOT be offered (locked).
        assert!(
            !d.actions
                .iter()
                .any(|a| matches!(&a.kind, ActionKind::SetNamespace { .. })),
            "Set namespace action must NOT appear when items are installed: {:?}",
            d.actions.iter().map(|a| &a.label).collect::<Vec<_>>()
        );
    }

    #[test]
    fn activate_dialog_set_namespace_opens_input_mode() {
        // spec: TUI-53 - selecting the "Set namespace" action from the source
        // details dialog must close the dialog and open the namespace-input overlay
        // (namespace_input_active = true), NOT create a pending confirm-modal action.
        // This is the pure model's routing: no confirm step for a metadata edit.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snapshot_with_namespace(None));

        // Manually set up a dialog with a SetNamespace action selected.
        app.dialog = Some(crate::tui::app::Dialog {
            title: "local/agents".to_string(),
            detail: vec!["namespace: (none)".to_string()],
            actions: vec![crate::tui::app::DialogAction {
                label: "Set namespace".to_string(),
                kind: ActionKind::SetNamespace {
                    source: "local/agents".to_string(),
                },
                description: "Set namespace prefix for local/agents".to_string(),
                learn_ref: None,
            }],
            selected: 0,
        });

        app.activate_dialog();

        // Dialog must be gone (activate_dialog takes it).
        assert!(
            app.dialog.is_none(),
            "activate_dialog must close the dialog"
        );
        // Namespace-input mode must be active.
        assert!(
            app.namespace_input_active,
            "activate_dialog(SetNamespace) must open namespace-input mode"
        );
        assert_eq!(
            app.namespace_input_source.as_deref(),
            Some("local/agents"),
            "namespace_input_source must be set to the source name"
        );
        // No confirm modal: SetNamespace bypasses TUI-24 gating.
        assert!(
            !app.modal_visible,
            "SetNamespace must NOT open a confirm modal"
        );
        assert!(
            app.pending_action.is_none(),
            "SetNamespace must NOT set a pending action"
        );
    }

    #[test]
    fn namespace_input_char_appends_and_backspace_removes() {
        // spec: TUI-53 - characters route into the namespace-input buffer while
        // namespace_input_active is true; Backspace removes the last character.
        let mut app = App::new(String::new(), None, None);
        app.namespace_input_active = true;

        app.apply_intent(Intent::NamespaceInputChar('j'));
        app.apply_intent(Intent::NamespaceInputChar('k'));
        assert_eq!(app.namespace_input_text, "jk");

        app.apply_intent(Intent::NamespaceInputBackspace);
        assert_eq!(app.namespace_input_text, "j");
    }

    #[test]
    fn cancel_while_namespace_input_active_clears_input_mode() {
        // spec: TUI-53 - Esc/CancelAction while in namespace-input mode cancels
        // without making any change: namespace_input_active is cleared, source is
        // cleared, text is cleared, and no action is pending.
        let mut app = App::new(String::new(), None, None);
        app.namespace_input_active = true;
        app.namespace_input_source = Some("local/agents".to_string());
        app.namespace_input_text = "partial".to_string();

        app.apply_intent(Intent::CancelAction);

        assert!(
            !app.namespace_input_active,
            "namespace-input mode must be cleared on cancel"
        );
        assert!(
            app.namespace_input_source.is_none(),
            "namespace_input_source must be cleared on cancel"
        );
        assert!(
            app.namespace_input_text.is_empty(),
            "namespace-input text must be cleared on cancel"
        );
        assert!(
            app.pending_action.is_none(),
            "no action must be pending after cancel"
        );
    }

    // --- DEP-40: dependency tree surfaced in the Learn confirm ---

    #[test]
    fn learn_ref_qualifies_with_source() {
        // spec: DEP-40 - the previewed ref must match what action::execute installs
        // (`{source}#{item_key}`), so the tree shown is the tree that gets applied.
        // A bare key is used only when no source is recorded.
        assert_eq!(
            learn_ref("skill:review", "local/agents"),
            "local/agents#skill:review"
        );
        assert_eq!(learn_ref("skill:review", ""), "skill:review");
    }

    #[test]
    fn initiate_learn_queues_a_learn_preview_request() {
        // spec: DEP-40 - choosing to install an Available item stages the Learn
        // confirm AND queues a learn-preview request (the source-qualified ref) for
        // the I/O layer to resolve the dependency tree. Without this the confirm
        // could never carry a tree.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::AvailableItem(_)))
            .expect("an available item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionLearn);

        assert!(app.modal_visible, "learn must open the confirm modal");
        assert!(
            matches!(
                app.pending_action.as_ref().map(|p| &p.kind),
                Some(ActionKind::Learn { .. })
            ),
            "a Learn action must be pending"
        );
        // The fixture's available item is `agent:dev` from `local/agents`.
        assert_eq!(
            app.pending_learn_ref.as_deref(),
            Some("local/agents#agent:dev"),
            "initiate_learn must queue the source-qualified learn ref for preview"
        );
        // The tree is not computed yet (that is the I/O layer's job).
        assert!(
            app.pending_action.as_ref().unwrap().dep_tree.is_none(),
            "the tree is filled in later by the I/O layer, not by the pure model"
        );
    }

    #[test]
    fn set_learn_dep_tree_attaches_tree_to_confirm() {
        // spec: DEP-40 - the I/O layer stashes the resolved dependency tree onto
        // the pending Learn action via set_learn_dep_tree; the confirm state then
        // carries it for the modal to render. A regression that drops the tree from
        // the confirm fails here.
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(
            ActionKind::Learn {
                item_key: "skill:review".to_string(),
                source: "local/agents".to_string(),
            },
            "Install skill:review from local/agents?".to_string(),
        ));
        let tree = "review (selected)\n  dev (dependency)".to_string();
        app.set_learn_dep_tree(Some(tree.clone()));
        assert_eq!(
            app.pending_action.as_ref().unwrap().dep_tree.as_deref(),
            Some(tree.as_str()),
            "set_learn_dep_tree must attach the tree to the pending Learn action"
        );
    }

    #[test]
    fn decline_clears_queued_learn_preview() {
        // spec: DEP-41 - declining a Learn (CancelAction) installs nothing: the
        // queued learn-preview request and pending action are dropped.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::AvailableItem(_)))
            .expect("an available item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionLearn);
        assert!(app.pending_learn_ref.is_some(), "learn queued a preview");

        app.apply_intent(Intent::CancelAction);
        assert!(
            app.pending_action.is_none(),
            "decline clears the pending Learn"
        );
        assert!(
            app.pending_learn_ref.is_none(),
            "decline drops the queued learn-preview request (nothing installed)"
        );
    }

    #[test]
    fn pending_learn_ref_survives_a_non_confirm_intent_without_panic() {
        // spec: DEP-40 - the event loop consumes `pending_learn_ref` (.take()) only
        // AFTER routing the intent. If a different, non-confirm intent (e.g. a cursor
        // move) is applied while a learn-preview is still queued, the pure model must
        // not panic and must leave the queued ref intact for the I/O layer to drain
        // on the next pass. This pins that movement does not disturb the queued ref.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::AvailableItem(_)))
            .expect("an available item should be visible");
        app.selected = idx;
        app.apply_intent(Intent::ActionLearn);
        let queued = app
            .pending_learn_ref
            .clone()
            .expect("learn must queue a preview ref");

        // A movement intent fires before the event loop drains the queued ref.
        app.apply_intent(Intent::MoveUp);
        app.apply_intent(Intent::MoveDown);

        // State stays sane: the Learn is still pending and the queued ref is intact.
        assert!(
            matches!(
                app.pending_action.as_ref().map(|p| &p.kind),
                Some(ActionKind::Learn { .. })
            ),
            "the pending Learn must survive an interleaved movement intent"
        );
        assert_eq!(
            app.pending_learn_ref.as_deref(),
            Some(queued.as_str()),
            "the queued learn-preview ref must NOT be disturbed by a non-confirm intent"
        );
        assert!(app.modal_visible, "the confirm modal stays open");
    }

    #[test]
    fn set_learn_dep_tree_none_keeps_confirm_plain() {
        // spec: DEP-40 - the no-deps case: the I/O layer calls
        // set_learn_dep_tree(None) when the closure adds nothing. Even if a stale tree
        // was previously attached, passing None must clear it so the confirm stays a
        // plain prompt with no stray closure. A regression that ignored a None (only
        // ever set Some) would leave the stale tree and fail here.
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(
            ActionKind::Learn {
                item_key: "skill:solo".to_string(),
                source: "local/agents".to_string(),
            },
            "Install skill:solo from local/agents?".to_string(),
        ));
        // First a tree is attached...
        app.set_learn_dep_tree(Some("- skill:solo [selected]".to_string()));
        assert!(
            app.pending_action.as_ref().unwrap().dep_tree.is_some(),
            "precondition: a tree was attached"
        );
        // ...then the no-deps verdict clears it.
        app.set_learn_dep_tree(None);
        assert!(
            app.pending_action.as_ref().unwrap().dep_tree.is_none(),
            "set_learn_dep_tree(None) must clear the tree so the confirm stays plain"
        );
    }

    // --- TUI-11: collapsed set used for Source/KindBucket; groups use boolean ---

    /// Helper: build an app with the standard snapshot and return the index of
    /// the Source node under Installed (id = "installed-source:local/agents").
    fn app_with_source_node() -> (App, usize) {
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::Source(_)))
            .expect("a Source node should be visible");
        (app, idx)
    }

    #[test]
    fn toggle_expand_on_source_removes_items_from_visible() {
        // spec: TUI-11 - ToggleExpand on a Source node collapses it, hiding its
        // descendant items from visible. A second ToggleExpand restores them.
        let (mut app, idx) = app_with_source_node();
        app.selected = idx;
        let source_id = app.visible[idx].id.clone();

        // Initially Source is expanded (auto-expanded): items should be visible.
        let items_before = app
            .visible
            .iter()
            .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)));
        assert!(items_before, "items should be visible before toggle");

        // First ToggleExpand: collapses the source.
        app.apply_intent(Intent::ToggleExpand);
        assert!(
            app.collapsed.contains(&source_id),
            "ToggleExpand on Source must insert id into collapsed set"
        );
        let items_after_collapse = app
            .visible
            .iter()
            .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)));
        assert!(
            !items_after_collapse,
            "items must be absent from visible after collapsing the Source"
        );

        // Second ToggleExpand: restores children.
        // (selection may have moved; re-locate the source node)
        if let Some(new_idx) = app.visible.iter().position(|n| n.id == source_id) {
            app.selected = new_idx;
        }
        app.apply_intent(Intent::ToggleExpand);
        assert!(
            !app.collapsed.contains(&source_id),
            "second ToggleExpand must remove Source from collapsed set"
        );
        let items_restored = app
            .visible
            .iter()
            .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)));
        assert!(
            items_restored,
            "items must reappear in visible after second ToggleExpand"
        );
    }

    #[test]
    fn collapse_then_expand_on_source_hides_and_restores_items() {
        // spec: TUI-11 - explicit Collapse/Expand intents on a Source node must
        // respectively hide and restore its descendant items.
        let (mut app, idx) = app_with_source_node();
        app.selected = idx;
        let source_id = app.visible[idx].id.clone();

        // Collapse.
        app.apply_intent(Intent::Collapse);
        assert!(
            app.collapsed.contains(&source_id),
            "Collapse must add Source to collapsed set"
        );
        let items_hidden = app
            .visible
            .iter()
            .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)));
        assert!(!items_hidden, "items must be hidden after Collapse");

        // Expand.
        if let Some(new_idx) = app.visible.iter().position(|n| n.id == source_id) {
            app.selected = new_idx;
        }
        app.apply_intent(Intent::Expand);
        assert!(
            !app.collapsed.contains(&source_id),
            "Expand must remove Source from collapsed set"
        );
        let items_restored = app
            .visible
            .iter()
            .any(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledItem(_)));
        assert!(items_restored, "items must reappear after Expand");
    }

    #[test]
    fn collapse_on_deep_already_collapsed_leaf_jumps_to_parent() {
        // spec: TUI-11 - the parent-jump fallback. After the set_expanded
        // consolidation, Collapse on a non-auto leaf that is ALREADY collapsed
        // (not in `expanded`) and sits at depth>0 must move the selection up to
        // its parent row, not no-op. The fallback fires precisely when
        // set_expanded returns false (nothing removed) AND the node is a non-auto
        // leaf already collapsed AND depth>0; this pins all three guards at once.
        let mut app = App::new(String::new(), None, None);
        // A Source parent (auto-expanded, depth 0) followed by an InstalledItem
        // child (non-auto, depth 1) that is NOT in `expanded` (already collapsed).
        app.visible = vec![
            FlatNode {
                id: "installed-source:local/agents".into(),
                label: "local/agents".into(),
                depth: 0,
                expandable: true,
                expanded: true,
                node: TreeNode::Source(crate::tui::tree::SourceInfo {
                    name: "local/agents".into(),
                    installed: true,
                }),
            },
            FlatNode {
                id: "installed-item:skill:review".into(),
                label: "review".into(),
                depth: 1,
                expandable: true,
                expanded: false,
                node: TreeNode::InstalledItem(crate::tui::tree::InstalledInfo {
                    key: "skill:review".into(),
                    display_key: "skill:review".into(),
                    name: "review".into(),
                    source: "local/agents".into(),
                    kind: ItemKind::Skill,
                    commit: "abc12345".into(),
                    description: None,
                    deps: vec![],
                    stale: false,
                }),
            },
        ];
        // Select the deep, already-collapsed leaf.
        app.selected = 1;
        assert!(
            !app.expanded.contains("installed-item:skill:review"),
            "precondition: the leaf is already collapsed (not in expanded)"
        );
        app.apply_intent(Intent::Collapse);
        assert_eq!(
            app.selected, 0,
            "Collapse on a deep already-collapsed non-auto leaf must jump to the parent row"
        );
        // The fallback must NOT have spuriously touched the expansion sets.
        assert!(
            app.expanded.is_empty(),
            "the parent-jump fallback must not insert into the expanded set"
        );
        assert!(
            app.collapsed.is_empty(),
            "the parent-jump fallback must not insert into the collapsed set"
        );
    }

    #[test]
    fn collapse_on_expanded_leaf_collapses_in_place_without_parent_jump() {
        // spec: TUI-11 - the contrast to the parent-jump: when the non-auto leaf
        // IS expanded, Collapse removes it from `expanded` (set_expanded returns
        // true) and must NOT jump to the parent. This distinguishes the
        // "first collapse" from the "already collapsed -> jump" behavior, proving
        // the fallback is gated on set_expanded having returned false.
        let mut app = App::new(String::new(), None, None);
        app.visible = vec![
            FlatNode {
                id: "installed-source:local/agents".into(),
                label: "local/agents".into(),
                depth: 0,
                expandable: true,
                expanded: true,
                node: TreeNode::Source(crate::tui::tree::SourceInfo {
                    name: "local/agents".into(),
                    installed: true,
                }),
            },
            FlatNode {
                id: "installed-item:skill:review".into(),
                label: "review".into(),
                depth: 1,
                expandable: true,
                expanded: true,
                node: TreeNode::InstalledItem(crate::tui::tree::InstalledInfo {
                    key: "skill:review".into(),
                    display_key: "skill:review".into(),
                    name: "review".into(),
                    source: "local/agents".into(),
                    kind: ItemKind::Skill,
                    commit: "abc12345".into(),
                    description: None,
                    deps: vec![],
                    stale: false,
                }),
            },
        ];
        // Mark the leaf as currently expanded.
        app.expanded.insert("installed-item:skill:review".into());
        app.selected = 1;
        app.apply_intent(Intent::Collapse);
        assert!(
            !app.expanded.contains("installed-item:skill:review"),
            "Collapse on an expanded leaf must remove it from the expanded set"
        );
        assert_eq!(
            app.selected, 1,
            "the first Collapse (in-place) must NOT jump to the parent"
        );
    }

    #[test]
    fn group_node_toggle_does_not_insert_into_collapsed() {
        // spec: TUI-11 - toggling an InstalledGroup or AvailableGroup must NOT
        // insert the group id into `self.collapsed` (that is reserved for
        // Source/KindBucket). Groups use the `installed_collapsed` /
        // `available_collapsed` booleans exclusively. Inserting a group id into
        // `collapsed` would be a double-toggle and break the model.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());

        // Toggle the InstalledGroup.
        let ig_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::InstalledGroup))
            .expect("InstalledGroup must be visible");
        let ig_id = app.visible[ig_idx].id.clone();
        app.selected = ig_idx;
        app.apply_intent(Intent::ToggleExpand);
        assert!(
            app.installed_collapsed,
            "ToggleExpand on InstalledGroup must set installed_collapsed=true"
        );
        assert!(
            !app.collapsed.contains(&ig_id),
            "InstalledGroup id must NOT be inserted into the collapsed set"
        );

        // Toggle the AvailableGroup.
        let ag_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, crate::tui::tree::TreeNode::AvailableGroup))
            .expect("AvailableGroup must be visible");
        let ag_id = app.visible[ag_idx].id.clone();
        app.selected = ag_idx;
        app.apply_intent(Intent::ToggleExpand);
        assert!(
            app.available_collapsed,
            "ToggleExpand on AvailableGroup must set available_collapsed=true"
        );
        assert!(
            !app.collapsed.contains(&ag_id),
            "AvailableGroup id must NOT be inserted into the collapsed set"
        );
    }

    // --- TUI-21 TUI-24: initiate_unmeld produces forget:true ---

    #[test]
    fn initiate_unmeld_produces_forget_true_and_opens_modal() {
        // spec: TUI-21 TUI-24 - pressing unmeld on a Source node queues a
        // destructive Unmeld{forget:true} action and shows the confirm modal.
        // The action must NOT execute until confirmed (gated by take_pending_action).
        let mut app = App::new(String::new(), None, None);
        // Wire a Source node directly into visible (simpler than seeding a full
        // snapshot since initiate_unmeld only inspects the selected node).
        app.visible = vec![FlatNode {
            id: "installed-source:local/agents".into(),
            label: "local/agents".into(),
            depth: 1,
            expandable: false,
            expanded: true,
            node: crate::tui::tree::TreeNode::Source(crate::tui::tree::SourceInfo {
                name: "local/agents".into(),
                installed: true,
            }),
        }];
        app.selected = 0;
        app.apply_intent(Intent::ActionUnmeld);

        assert!(
            app.modal_visible,
            "unmeld must open the confirm modal (TUI-24 gating)"
        );
        let pending = app
            .pending_action
            .as_ref()
            .expect("unmeld must set a pending action");
        assert!(
            matches!(
                &pending.kind,
                ActionKind::Unmeld { name, forget: true } if name == "local/agents"
            ),
            "pending action must be Unmeld{{forget:true}} for the selected source, got: {:?}",
            pending.kind
        );
        assert!(
            pending.description.contains("local/agents"),
            "confirm message must mention the source name"
        );
        // The action has not executed yet (gated by confirmation).
        assert!(
            !app.mutating,
            "mutating must not be set until take_pending_action is called"
        );
    }

    #[test]
    fn initiate_unmeld_forget_true_survives_confirmation() {
        // spec: TUI-21 TUI-24 - the forget:true flag must survive through the
        // confirm modal (take_pending_action). A bug that reset forget to false
        // or dropped it would leave installed items behind after unmeld.
        let mut app = App::new(String::new(), None, None);
        app.visible = vec![FlatNode {
            id: "installed-source:test-source".into(),
            label: "test-source".into(),
            depth: 1,
            expandable: false,
            expanded: true,
            node: crate::tui::tree::TreeNode::Source(crate::tui::tree::SourceInfo {
                name: "test-source".into(),
                installed: true,
            }),
        }];
        app.selected = 0;
        app.apply_intent(Intent::ActionUnmeld);

        let taken = app
            .take_pending_action()
            .expect("take_pending_action must yield the action");
        assert!(
            matches!(taken.kind, ActionKind::Unmeld { forget: true, .. }),
            "forget:true must survive take_pending_action: {:?}",
            taken.kind
        );
        assert!(app.mutating, "mutating flag set after take");
    }

    // --- TUI-26: the Enter details-and-actions dialog ---

    fn select_node(app: &mut App, pred: impl Fn(&TreeNode) -> bool) {
        let idx = app
            .visible
            .iter()
            .position(|n| pred(&n.node))
            .expect("a matching node must be visible");
        app.selected = idx;
    }

    #[test]
    fn enter_on_available_item_opens_install_dialog() {
        // spec: TUI-26 - Enter on an available item opens a dialog whose action is
        // Install for that item (not an expand-toggle).
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::AvailableItem(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a dialog must open");
        assert_eq!(d.actions.len(), 1);
        assert_eq!(d.actions[0].label, "Install");
        assert!(matches!(
            &d.actions[0].kind,
            ActionKind::Learn { item_key, .. } if item_key == "agent:dev"
        ));
        // An Install action carries the learn-ref so the closure preview fires.
        assert!(d.actions[0].learn_ref.is_some());
    }

    #[test]
    fn enter_on_installed_item_opens_forget_dialog() {
        // spec: TUI-26 - Enter on an installed item offers Forget.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::InstalledItem(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a dialog must open");
        assert_eq!(d.actions[0].label, "Forget");
        assert!(matches!(
            &d.actions[0].kind,
            ActionKind::Forget { item_key } if item_key == "skill:review"
        ));
    }

    #[test]
    fn installed_item_dialog_shows_out_of_date_status_when_stale() {
        // spec: TUI-63 - M2: the item details dialog must surface the same
        // out-of-date state the browse row does, so a user who opened the
        // dialog (rather than reading the row glyph) still sees it.
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.installed[0].stale = true;
        app.apply_snapshot(snap);
        select_node(&mut app, |n| matches!(n, TreeNode::InstalledItem(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a dialog must open");
        assert!(
            d.detail.iter().any(|l| l.contains("out of date")),
            "stale installed item's dialog must note it is out of date: {:?}",
            d.detail
        );
    }

    #[test]
    fn installed_item_dialog_omits_status_line_when_current() {
        // spec: TUI-63 - the contrast case: a current (non-stale) item's dialog
        // must NOT carry the out-of-date line.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot()); // stale defaults to false
        select_node(&mut app, |n| matches!(n, TreeNode::InstalledItem(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a dialog must open");
        assert!(
            !d.detail.iter().any(|l| l.contains("out of date")),
            "a current item's dialog must not claim it is out of date: {:?}",
            d.detail
        );
    }

    // --- TUI-77: the meld input takes `meld` flags ---

    #[test]
    fn parse_meld_line_takes_meld_flags() {
        // spec: TUI-77 - the spec and its flags parse with `mind meld`'s own
        // argument definition.
        let args = parse_meld_line(
            "owner/repo --pin branch=dev --profile full,extra --no-default-profile",
        )
        .expect("parse");
        assert_eq!(args.repo.as_deref(), Some("owner/repo"));
        assert_eq!(args.pin.as_deref(), Some("branch=dev"));
        assert_eq!(args.profiles, vec!["full,extra".to_string()]);
        assert!(args.no_default_profile);
        let args = parse_meld_line("  owner/repo  ").expect("a bare spec parses");
        assert_eq!(
            args,
            crate::cli::MeldArgs {
                repo: Some("owner/repo".to_string()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn parse_meld_line_rejects_what_meld_rejects() {
        // spec: TUI-77 - an unknown flag, a global flag, a clap conflict, and
        // a missing spec are each an error naming the problem.
        let err = parse_meld_line("owner/repo --bogus").unwrap_err();
        assert!(err.contains("--bogus"), "{err}");
        assert!(
            !err.starts_with("error:"),
            "the clap prefix is stripped: {err}"
        );
        assert!(!err.contains('\n'), "one line: {err}");
        assert!(parse_meld_line("owner/repo --yes").is_err());
        assert!(parse_meld_line("owner/repo --json").is_err());
        let err = parse_meld_line("owner/repo --register-only --profile full").unwrap_err();
        assert!(
            err.contains("--register-only") && err.contains("--profile"),
            "{err}"
        );
        let err = parse_meld_line("--pin branch=dev").unwrap_err();
        assert!(err.contains("repo spec"), "{err}");
    }

    #[test]
    fn editing_the_meld_input_clears_a_parse_error() {
        // spec: TUI-77 - the inline error describes the submitted line only.
        let mut app = App::new(String::new(), None, None);
        app.apply_intent(Intent::ActionMeld);
        app.set_error("unexpected argument '--bogus' found".to_string());
        app.apply_intent(Intent::SpecInputBackspace);
        assert!(app.error.is_none());
        app.set_error("again".to_string());
        app.apply_intent(Intent::SpecInputChar('x'));
        assert!(app.error.is_none());
    }

    #[test]
    fn preview_meld_runs_with_no_flags() {
        // spec: TUI-77 - a confirmed registry preview melds with no flags.
        let ActionKind::Meld { args } = ActionKind::meld("github.com/a/repo") else {
            panic!("meld() builds a Meld");
        };
        assert_eq!(
            *args,
            crate::cli::MeldArgs {
                repo: Some("github.com/a/repo".to_string()),
                ..Default::default()
            }
        );
    }

    // --- TUI-78: profiles in the details dialogs ---

    fn profile_snapshot() -> Snapshot {
        let mut snap = make_snapshot();
        snap.source_profiles.insert(
            "local/agents".to_string(),
            crate::tui::data::SourceProfiles {
                declared: vec!["default".to_string(), "full".to_string()],
                enabled: vec!["default".to_string()],
            },
        );
        snap.installed[0].profiles = vec!["default".to_string()];
        snap
    }

    fn open_source_dialog(snap: Snapshot) -> App {
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snap);
        select_node(&mut app, |n| matches!(n, TreeNode::Source(_)));
        app.apply_intent(Intent::OpenDialog);
        app
    }

    #[test]
    fn source_dialog_lists_profiles_and_offers_toggles_before_unmeld() {
        // spec: TUI-78 - declared profiles with enabled ones marked, and one
        // Enable/Disable action each, ahead of Unmeld.
        let app = open_source_dialog(profile_snapshot());
        let d = app.dialog.as_ref().expect("a source dialog must open");
        assert!(
            d.detail
                .iter()
                .any(|l| l == "profiles:  default (enabled), full"),
            "{:?}",
            d.detail
        );
        let labels: Vec<&str> = d.actions.iter().map(|a| a.label.as_str()).collect();
        let disable = labels.iter().position(|l| *l == "Disable profile default");
        let enable = labels.iter().position(|l| *l == "Enable profile full");
        let unmeld = labels.iter().position(|l| *l == "Unmeld");
        assert!(disable.is_some() && enable.is_some(), "{labels:?}");
        assert!(disable < unmeld && enable < unmeld, "{labels:?}");
        assert_eq!(
            unmeld,
            Some(labels.len() - 1),
            "Unmeld stays last: {labels:?}"
        );
        let kinds: Vec<&ActionKind> = d.actions.iter().map(|a| &a.kind).collect();
        assert!(kinds.iter().any(|k| matches!(
            k,
            ActionKind::EnableProfile { source, profile }
                if source == "local/agents" && profile == "full"
        )));
        assert!(kinds.iter().any(|k| matches!(
            k,
            ActionKind::DisableProfile { source, profile }
                if source == "local/agents" && profile == "default"
        )));
    }

    // --- TUI-83 / TUI-84: hook results ---

    fn hook_record(
        item: Option<&str>,
        label: &str,
        outcome: crate::hook::log::Outcome,
        at: &str,
    ) -> crate::hook::log::HookRecord {
        crate::hook::log::HookRecord {
            at: at.to_string(),
            run: "r".into(),
            verb: "meld".into(),
            event: "install".into(),
            label: label.into(),
            source: "local/agents".into(),
            item: item.map(str::to_string),
            command: "make".into(),
            replaced: Vec::new(),
            commit: None,
            outcome,
            exit_code: Some(2),
            signal: None,
            duration_ms: Some(840),
            error: None,
            log: None,
        }
    }

    #[test]
    fn dialogs_show_the_newest_hook_result_for_what_they_describe() {
        // spec: TUI-83
        use crate::hook::log::Outcome;
        let mut snap = make_snapshot();
        snap.hook_results = vec![
            hook_record(None, "setup", Outcome::Ok, "2026-10-27T10:00:00Z"),
            hook_record(None, "setup", Outcome::Failed, "2026-10-28T10:00:00Z"),
            hook_record(
                Some("skill:review"),
                "install",
                Outcome::Failed,
                "2026-10-28T11:00:00Z",
            ),
        ];
        let app = open_source_dialog(snap.clone());
        let d = app.dialog.as_ref().unwrap();
        assert!(
            d.detail
                .iter()
                .any(|l| l
                    == "last hook: failed install 'setup' (exit 2, 840ms) 2026-10-28T10:00:00Z"),
            "the source's own newest hook, not the item's: {:?}",
            d.detail
        );

        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snap);
        select_node(&mut app, |n| matches!(n, TreeNode::InstalledItem(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().unwrap();
        assert!(
            d.detail
                .iter()
                .any(|l| l == "last hook: failed install (exit 2, 840ms) 2026-10-28T11:00:00Z"),
            "the item's own hook, no repeated label: {:?}",
            d.detail
        );
    }

    #[test]
    fn dialogs_without_hook_history_show_no_hook_line() {
        // spec: TUI-83
        let app = open_source_dialog(make_snapshot());
        let d = app.dialog.as_ref().unwrap();
        assert!(!d.detail.iter().any(|l| l.starts_with("last hook:")));
    }

    #[test]
    fn a_hook_error_points_at_the_hook_history() {
        // spec: TUI-84
        let failed = crate::error::MindError::HookFailed {
            event: "install",
            label: "setup".into(),
            identity: "local/agents".into(),
            command: "make".into(),
            status: None,
            reason: String::new(),
            streamed: true,
        };
        let text = action_error_text(&failed);
        assert!(
            text.ends_with("\nsee `mind hooks history --limit 1 --show` for the hook's result"),
            "{text}"
        );
        let other = crate::error::MindError::GitNotFound;
        assert!(!action_error_text(&other).contains("hooks history"));
    }

    #[test]
    fn source_dialog_without_profiles_is_unchanged() {
        // spec: TUI-78 - a source with no profiles adds no line and no action.
        let app = open_source_dialog(make_snapshot());
        let d = app.dialog.as_ref().unwrap();
        assert!(!d.detail.iter().any(|l| l.starts_with("profiles:")));
        assert!(!d.actions.iter().any(|a| matches!(
            a.kind,
            ActionKind::EnableProfile { .. } | ActionKind::DisableProfile { .. }
        )));
    }

    #[test]
    fn activating_a_profile_action_arms_its_preview() {
        // spec: TUI-78 - choosing Enable/Disable opens the confirm modal and
        // asks the event loop for the change's preview.
        let mut app = open_source_dialog(profile_snapshot());
        let idx = app
            .dialog
            .as_ref()
            .unwrap()
            .actions
            .iter()
            .position(|a| a.label == "Enable profile full")
            .unwrap();
        app.dialog.as_mut().unwrap().selected = idx;
        app.activate_dialog();
        assert!(app.modal_visible);
        assert_eq!(
            app.pending_profile_preview,
            Some(ProfilePreviewRequest {
                source: "local/agents".to_string(),
                profiles: vec!["full".to_string()],
                enable: true,
            })
        );
        assert!(matches!(
            app.pending_action.as_ref().unwrap().kind,
            ActionKind::EnableProfile { .. }
        ));
    }

    #[test]
    fn source_dialog_offers_install_enabled_profiles_first() {
        // spec: TUI-79 - with an enabled profile, the dialog offers installing
        // the enabled profiles' members ahead of Install-all; choosing it arms
        // a preview over every enabled profile.
        let mut app = open_source_dialog(profile_snapshot());
        let d = app.dialog.as_ref().unwrap();
        let labels: Vec<&str> = d.actions.iter().map(|a| a.label.as_str()).collect();
        let enabled = labels
            .iter()
            .position(|l| *l == "Install enabled profiles (default)")
            .expect("offered");
        let all = labels
            .iter()
            .position(|l| l.starts_with("Install all available"))
            .expect("still offered");
        assert!(enabled < all, "{labels:?}");

        app.dialog.as_mut().unwrap().selected = enabled;
        app.activate_dialog();
        assert!(app.modal_visible);
        assert_eq!(
            app.pending_profile_preview,
            Some(ProfilePreviewRequest {
                source: "local/agents".to_string(),
                profiles: vec!["default".to_string()],
                enable: true,
            })
        );
        assert_eq!(
            app.pending_action.as_ref().unwrap().kind,
            ActionKind::InstallProfiles {
                source: "local/agents".to_string(),
                profiles: vec!["default".to_string()],
            }
        );

        // No enabled profile, no action.
        let mut snap = profile_snapshot();
        snap.source_profiles
            .get_mut("local/agents")
            .unwrap()
            .enabled
            .clear();
        let app = open_source_dialog(snap);
        assert!(
            !app.dialog
                .as_ref()
                .unwrap()
                .actions
                .iter()
                .any(|a| matches!(a.kind, ActionKind::InstallProfiles { .. }))
        );
    }

    #[test]
    fn install_enabled_preview_lists_installs_or_says_nothing() {
        // spec: TUI-79
        let mut app = App::new(String::new(), None, None);
        let kind = ActionKind::InstallProfiles {
            source: "s".to_string(),
            profiles: vec!["default".to_string()],
        };
        app.pending_action = Some(PendingAction::new(kind.clone(), "Install?".to_string()));
        app.apply_profile_preview(Ok(crate::commands::ProfileChangePreview {
            install: vec!["skill:b".to_string()],
            ..Default::default()
        }));
        assert_eq!(
            app.pending_action.as_ref().unwrap().description,
            "Install?\n\nInstalls:\n  skill:b"
        );
        app.pending_action = Some(PendingAction::new(kind, "Install?".to_string()));
        app.apply_profile_preview(Ok(Default::default()));
        assert_eq!(
            app.pending_action.as_ref().unwrap().description,
            "Install?\n\nNothing to install; every member is installed."
        );
    }

    #[test]
    fn a_link_conflict_offers_a_forced_retry_of_an_install() {
        // spec: TUI-80 - an install stopped by a target mind did not create
        // re-arms the same install as Forced behind a fresh confirm.
        let occupied = crate::error::MindError::LinkOccupied {
            path: "/home/u/.claude/skills/b".to_string(),
        };
        let learn = ActionKind::Learn {
            item_key: "skill:b".to_string(),
            source: "s".to_string(),
        };
        let mut app = App::new(String::new(), None, None);
        // spec: TUI-15 -- the failed action set `mutating`; the retry offer
        // must clear it, or declining leaves the poll off for good.
        app.mutating = true;
        app.offer_force_retry(learn.clone(), &occupied);
        assert!(
            !app.is_mutating(),
            "the poll resumes behind the retry offer"
        );
        assert!(app.modal_visible);
        assert!(app.error.is_none());
        let pending = app.pending_action.as_ref().unwrap();
        assert_eq!(pending.kind, ActionKind::Forced(Box::new(learn.clone())));
        assert!(
            pending.description.contains("/home/u/.claude/skills/b")
                && pending.description.contains("--force"),
            "{}",
            pending.description
        );

        // An already-forced retry, a non-install action, or another error is
        // a plain error.
        for (kind, err) in [
            (ActionKind::Forced(Box::new(learn.clone())), &occupied),
            (ActionKind::Sync, &occupied),
            (
                learn,
                &crate::error::MindError::SourceNotFound {
                    name: "s".to_string(),
                },
            ),
        ] {
            let mut app = App::new(String::new(), None, None);
            app.offer_force_retry(kind, err);
            assert!(!app.modal_visible);
            assert!(app.pending_action.is_none());
            assert_eq!(app.error.as_deref(), Some(err.to_string().as_str()));
        }
    }

    #[test]
    fn force_pending_action_wraps_only_a_forceable_install_once() {
        // spec: TUI-82 - `f` on an install's confirm runs it Forced; any other
        // action (or one already forced) is left as it was.
        let learn = ActionKind::Learn {
            item_key: "skill:b".to_string(),
            source: "s".to_string(),
        };
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(learn.clone(), String::new()));
        assert!(app.force_pending_action());
        let forced = ActionKind::Forced(Box::new(learn));
        assert_eq!(app.pending_action.as_ref().unwrap().kind, forced);
        assert!(
            !app.force_pending_action(),
            "a forced action is not re-wrapped"
        );
        assert_eq!(app.pending_action.as_ref().unwrap().kind, forced);

        app.pending_action = Some(PendingAction::new(ActionKind::Sync, String::new()));
        assert!(!app.force_pending_action());
        assert_eq!(app.pending_action.as_ref().unwrap().kind, ActionKind::Sync);
        app.pending_action = None;
        assert!(!app.force_pending_action());
    }

    #[test]
    fn apply_profile_preview_appends_installs_and_removals() {
        // spec: TUI-78 - the confirm description lists what the change does.
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(
            ActionKind::EnableProfile {
                source: "s".to_string(),
                profile: "full".to_string(),
            },
            "Enable profile 'full' of s?".to_string(),
        ));
        app.apply_profile_preview(Ok(crate::commands::ProfileChangePreview {
            install: vec!["skill:b".to_string(), "skill:c".to_string()],
            ..Default::default()
        }));
        assert_eq!(
            app.pending_action.as_ref().unwrap().description,
            "Enable profile 'full' of s?\n\nInstalls:\n  skill:b\n  skill:c"
        );

        app.pending_action = Some(PendingAction::new(
            ActionKind::DisableProfile {
                source: "s".to_string(),
                profile: "full".to_string(),
            },
            "Disable?".to_string(),
        ));
        app.apply_profile_preview(Ok(crate::commands::ProfileChangePreview {
            remove: vec!["skill:c".to_string()],
            kept: vec!["skill:b".to_string()],
            ..Default::default()
        }));
        assert_eq!(
            app.pending_action.as_ref().unwrap().description,
            "Disable?\n\nForgets:\n  skill:c\n\nKept (another item depends on it):\n  skill:b"
        );

        app.pending_action = Some(PendingAction::new(
            ActionKind::DisableProfile {
                source: "s".to_string(),
                profile: "full".to_string(),
            },
            "Disable?".to_string(),
        ));
        app.apply_profile_preview(Ok(Default::default()));
        assert_eq!(
            app.pending_action.as_ref().unwrap().description,
            "Disable?\n\nNo items are forgotten."
        );
    }

    #[test]
    fn apply_profile_preview_error_cancels_the_action() {
        // spec: TUI-78 TUI-24 - a failed preview cancels and shows the error.
        let mut app = App::new(String::new(), None, None);
        app.pending_action = Some(PendingAction::new(
            ActionKind::EnableProfile {
                source: "s".to_string(),
                profile: "nope".to_string(),
            },
            "Enable?".to_string(),
        ));
        app.modal_visible = true;
        app.apply_profile_preview(Err(crate::error::MindError::SourceNotFound {
            name: "s".to_string(),
        }));
        assert!(app.pending_action.is_none());
        assert!(!app.modal_visible);
        assert_eq!(
            app.error.as_deref(),
            Some(
                crate::error::MindError::SourceNotFound {
                    name: "s".to_string()
                }
                .to_string()
                .as_str()
            )
        );
    }

    #[test]
    fn installed_item_dialog_names_its_profiles() {
        // spec: TUI-78 PROF-29 - the item dialog names the profiles an item
        // was installed for, and notes a by-name install.
        let mut snap = profile_snapshot();
        snap.installed[0].explicit = true;
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snap);
        select_node(&mut app, |n| matches!(n, TreeNode::InstalledItem(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("item dialog");
        let at = d
            .detail
            .iter()
            .position(|l| l == "profiles: default (also installed by name)")
            .unwrap_or_else(|| panic!("{:?}", d.detail));
        let blank = d.detail.iter().position(String::is_empty).unwrap();
        assert!(at < blank, "ahead of the description: {:?}", d.detail);
    }

    #[test]
    fn enter_on_source_offers_bulk_actions_and_unmeld() {
        // spec: TUI-26 - a source dialog offers install-all, uninstall-all, and
        // unmeld. make_snapshot has one available and one installed item under
        // `local/agents`, so all three are present.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::Source(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a source dialog must open");
        let kinds: Vec<&ActionKind> = d.actions.iter().map(|a| &a.kind).collect();
        assert!(
            kinds
                .iter()
                .any(|k| matches!(k, ActionKind::Learn { item_key, .. } if item_key == "*")),
            "install-all action present: {kinds:?}"
        );
        assert!(
            kinds.iter().any(
                |k| matches!(k, ActionKind::Forget { item_key } if item_key == "local/agents#*")
            ),
            "uninstall-all action present: {kinds:?}"
        );
        assert!(
            kinds
                .iter()
                .any(|k| matches!(k, ActionKind::Unmeld { forget: true, .. })),
            "unmeld action present: {kinds:?}"
        );
    }

    #[test]
    fn enter_on_group_header_has_no_dialog_and_toggles() {
        // spec: TUI-26 - a group header has no details dialog; Enter falls back to
        // the toggle behavior (TUI-11), so no dialog opens and the group collapses.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::InstalledGroup));
        assert!(!app.installed_collapsed);
        app.apply_intent(Intent::OpenDialog);
        assert!(app.dialog.is_none(), "no dialog for a group header");
        assert!(app.installed_collapsed, "Enter toggled the group instead");
    }

    #[test]
    fn activate_dialog_sets_confirm_gated_pending_action() {
        // spec: TUI-26 - choosing a dialog action stashes it as the pending action
        // behind the confirm modal and closes the dialog; nothing runs yet.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::InstalledItem(_)));
        app.apply_intent(Intent::OpenDialog);
        app.activate_dialog();
        assert!(app.dialog.is_none(), "dialog closes on activate");
        assert!(app.modal_visible, "confirm modal opens");
        let pending = app.pending_action.as_ref().expect("a pending action");
        assert!(matches!(
            &pending.kind,
            ActionKind::Forget { item_key } if item_key == "skill:review"
        ));
    }

    #[test]
    fn activate_install_dialog_arms_learn_preview() {
        // spec: TUI-26 DEP-40 - activating an Install action arms the dependency
        // closure preview (pending_learn_ref) the event loop consumes.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::AvailableItem(_)));
        app.apply_intent(Intent::OpenDialog);
        app.activate_dialog();
        assert_eq!(
            app.pending_learn_ref.as_deref(),
            Some("local/agents#agent:dev"),
            "install must arm the closure preview"
        );
    }

    /// A snapshot with a source that has ONLY an installed item (nothing
    /// available): the source dialog must omit install-all.
    fn snapshot_installed_only() -> Snapshot {
        Snapshot {
            installed: vec![SnapshotInstalled {
                key: "skill:review".to_string(),
                display_key: "skill:review".to_string(),
                name: "review".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Skill,
                commit: "abc12345".to_string(),
                description: Some("Review skill".to_string()),
                deps: vec![],
                stale: false,
                path: None,
                recorded_hash: String::new(),
                ignore: vec![],
                profiles: vec![],
                explicit: false,
            }],
            available: vec![],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: std::collections::HashMap::new(),
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        }
    }

    /// A snapshot with a source that has ONLY an available item (nothing
    /// installed): the source dialog must omit uninstall-all.
    fn snapshot_available_only() -> Snapshot {
        Snapshot {
            installed: vec![],
            available: vec![SnapshotAvailable {
                key: "agent:dev".to_string(),
                display_key: "agent:dev".to_string(),
                name: "dev".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Agent,
                description: Some("Dev agent".to_string()),
                path: std::path::PathBuf::from("/fake/path"),
                deps: vec![],
            }],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: std::collections::HashMap::new(),
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        }
    }

    #[test]
    fn enter_on_unmanaged_item_opens_forget_dialog_with_warning() {
        // spec: TUI-26 UNM-5 - Enter on an unmanaged item opens a dialog whose only
        // action is Forget, keyed by the item's kind:name and carrying the
        // not-mind-managed warning in its confirm description (so the dialog path,
        // not just the direct `d` key, surfaces the warning).
        let mut app = App::new(String::new(), None, None);
        let mut snap = make_snapshot();
        snap.unmanaged = vec![crate::tui::data::SnapshotUnmanaged {
            key: "skill:hand-written".to_string(),
            display_key: "skill:hand-written".to_string(),
            name: "hand-written".to_string(),
            kind: ItemKind::Skill,
            paths: vec![std::path::PathBuf::from("/lobe/skills/hand-written")],
        }];
        app.apply_snapshot(snap);
        select_node(&mut app, |n| matches!(n, TreeNode::UnmanagedItem(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a dialog must open");
        assert_eq!(d.actions.len(), 1, "an unmanaged item offers only Forget");
        assert_eq!(d.actions[0].label, "Forget");
        assert!(matches!(
            &d.actions[0].kind,
            ActionKind::Forget { item_key } if item_key == "skill:hand-written"
        ));
        assert!(
            d.actions[0].description.contains("NOT managed by mind"),
            "the dialog's Forget must carry the not-mind-managed warning: {:?}",
            d.actions[0].description
        );
        // The detail block also marks the item as not mind-managed.
        assert!(
            d.detail.iter().any(|l| l.contains("not managed by mind")),
            "detail must note the item is not mind-managed: {:?}",
            d.detail
        );
        // An unmanaged Forget is not an install, so no closure preview is armed.
        assert!(
            d.actions[0].learn_ref.is_none(),
            "a Forget action carries no learn-ref"
        );
    }

    #[test]
    fn direct_install_key_and_dialog_install_produce_identical_action() {
        // spec: TUI-20 TUI-26 DEP-40 - both the direct `i` key (initiate_learn ->
        // node_actions) and the Enter dialog Install (open_dialog -> node_actions ->
        // activate_dialog) now build from the single node_actions source. For the
        // SAME selected AvailableItem they MUST queue an identical pending action:
        // same ActionKind, same confirm description string, and same learn_ref.
        // A divergence (e.g. one path qualifying the ref differently) regresses the
        // consolidation the refactor promised.
        let avail_idx = |app: &App| {
            app.visible
                .iter()
                .position(|n| matches!(&n.node, TreeNode::AvailableItem(_)))
                .expect("an available item should be visible")
        };

        // Direct `i` key path.
        let mut a1 = App::new(String::new(), None, None);
        a1.apply_snapshot(make_snapshot());
        a1.selected = avail_idx(&a1);
        a1.apply_intent(Intent::ActionLearn);
        let p1 = a1.pending_action.clone().expect("direct path pending");
        let ref1 = a1.pending_learn_ref.clone();

        // Dialog (Enter -> activate) path.
        let mut a2 = App::new(String::new(), None, None);
        a2.apply_snapshot(make_snapshot());
        a2.selected = avail_idx(&a2);
        a2.apply_intent(Intent::OpenDialog);
        a2.activate_dialog();
        let p2 = a2.pending_action.clone().expect("dialog path pending");
        let ref2 = a2.pending_learn_ref.clone();

        assert_eq!(
            p1.kind, p2.kind,
            "direct and dialog Install must produce the same ActionKind"
        );
        assert_eq!(
            p1.description, p2.description,
            "direct and dialog Install must produce the same confirm description"
        );
        assert_eq!(
            ref1, ref2,
            "direct and dialog Install must arm the same learn_ref for the closure preview"
        );
        // And the shared values are the expected ones for the fixture's `agent:dev`.
        assert!(matches!(
            &p1.kind,
            ActionKind::Learn { item_key, source }
                if item_key == "agent:dev" && source == "local/agents"
        ));
        assert_eq!(ref1.as_deref(), Some("local/agents#agent:dev"));
    }

    #[test]
    fn direct_forget_key_and_dialog_forget_produce_identical_action() {
        // spec: TUI-20 TUI-26 - the Forget mirror of the install identity test: the
        // direct `d` key (initiate_forget) and the Enter dialog Forget must yield the
        // same ActionKind and description (including, for an installed item, the
        // non-unmanaged prompt). Both flow through node_actions.
        let inst_idx = |app: &App| {
            app.visible
                .iter()
                .position(|n| matches!(&n.node, TreeNode::InstalledItem(_)))
                .expect("an installed item should be visible")
        };

        let mut a1 = App::new(String::new(), None, None);
        a1.apply_snapshot(make_snapshot());
        a1.selected = inst_idx(&a1);
        a1.apply_intent(Intent::ActionForget);
        let p1 = a1.pending_action.clone().expect("direct forget pending");

        let mut a2 = App::new(String::new(), None, None);
        a2.apply_snapshot(make_snapshot());
        a2.selected = inst_idx(&a2);
        a2.apply_intent(Intent::OpenDialog);
        a2.activate_dialog();
        let p2 = a2.pending_action.clone().expect("dialog forget pending");

        assert_eq!(
            p1.kind, p2.kind,
            "Forget ActionKind must match across paths"
        );
        assert_eq!(
            p1.description, p2.description,
            "Forget description must match across paths"
        );
        // Neither path arms a learn preview for a Forget.
        assert!(a1.pending_learn_ref.is_none() && a2.pending_learn_ref.is_none());
    }

    #[test]
    fn toggle_expand_on_non_expandable_non_auto_node_rebuilds_without_panic() {
        // spec: TUI-11 - the dev agent flagged the ToggleExpand
        // `else if !is_auto_expanded` branch: when the selected node is a non-auto
        // node that is NOT expandable (no children), set_expanded returns false but
        // the old code still called rebuild_tree(). The consolidated branch must
        // preserve that: a ToggleExpand here must rebuild (not panic, not corrupt
        // selection) and must NOT touch the expanded/collapsed sets.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        // A leaf AvailableItem with no children is non-auto and non-expandable.
        app.visible = vec![FlatNode {
            id: "available-item:agent:dev".into(),
            label: "dev".into(),
            depth: 2,
            expandable: false,
            expanded: false,
            node: TreeNode::AvailableItem(crate::tui::tree::AvailableInfo {
                key: "agent:dev".into(),
                display_key: "agent:dev".into(),
                name: "dev".into(),
                source: "local/agents".into(),
                kind: ItemKind::Agent,
                description: None,
                path: std::path::PathBuf::from("/fake"),
                deps: vec![],
            }),
        }];
        app.selected = 0;
        // Snapshot is still present, so rebuild_tree will rebuild from it; the key
        // assertion is that the call is reached and does not panic or mutate sets.
        app.apply_intent(Intent::ToggleExpand);
        assert!(
            !app.expanded.contains("available-item:agent:dev"),
            "toggling a non-expandable non-auto node must not insert into expanded"
        );
        assert!(
            app.collapsed.is_empty(),
            "toggling a non-expandable non-auto node must not touch the collapsed set"
        );
    }

    #[test]
    fn source_dialog_omits_install_all_when_nothing_available() {
        // spec: TUI-26 - "an action is omitted when it would do nothing": a source
        // with only installed items (nothing available) must NOT offer install-all,
        // but must still offer uninstall-all and unmeld.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snapshot_installed_only());
        select_node(&mut app, |n| matches!(n, TreeNode::Source(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a source dialog must open");
        let kinds: Vec<&ActionKind> = d.actions.iter().map(|a| &a.kind).collect();
        assert!(
            !kinds
                .iter()
                .any(|k| matches!(k, ActionKind::Learn { item_key, .. } if item_key == "*")),
            "install-all must be omitted with nothing available: {kinds:?}"
        );
        assert!(
            kinds.iter().any(
                |k| matches!(k, ActionKind::Forget { item_key } if item_key == "local/agents#*")
            ),
            "uninstall-all must still be present: {kinds:?}"
        );
        assert!(
            kinds.iter().any(|k| matches!(k, ActionKind::Unmeld { .. })),
            "unmeld is always present: {kinds:?}"
        );
    }

    #[test]
    fn source_dialog_omits_uninstall_all_when_nothing_installed() {
        // spec: TUI-26 - the mirror case: a source with only available items
        // (nothing installed) must NOT offer uninstall-all, but must still offer
        // install-all and unmeld.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(snapshot_available_only());
        select_node(&mut app, |n| matches!(n, TreeNode::Source(_)));
        app.apply_intent(Intent::OpenDialog);
        let d = app.dialog.as_ref().expect("a source dialog must open");
        let kinds: Vec<&ActionKind> = d.actions.iter().map(|a| &a.kind).collect();
        assert!(
            !kinds.iter().any(|k| matches!(k, ActionKind::Forget { .. })),
            "uninstall-all must be omitted with nothing installed: {kinds:?}"
        );
        assert!(
            kinds
                .iter()
                .any(|k| matches!(k, ActionKind::Learn { item_key, .. } if item_key == "*")),
            "install-all must still be present: {kinds:?}"
        );
        assert!(
            kinds.iter().any(|k| matches!(k, ActionKind::Unmeld { .. })),
            "unmeld is always present: {kinds:?}"
        );
    }

    #[test]
    fn open_dialog_does_not_mutate_pending_action_or_modal() {
        // spec: TUI-26 - opening the dialog is non-committal: it must NOT set a
        // pending action, show the confirm modal, or arm a learn preview. Only
        // activate_dialog does that. A regression that armed the action on open
        // would mutate without the user choosing anything.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::AvailableItem(_)));
        app.apply_intent(Intent::OpenDialog);
        assert!(app.dialog.is_some(), "the dialog opened");
        assert!(
            app.pending_action.is_none(),
            "opening a dialog must not set a pending action"
        );
        assert!(
            !app.modal_visible,
            "opening a dialog must not show the confirm modal"
        );
        assert!(
            app.pending_learn_ref.is_none(),
            "opening a dialog must not arm the closure preview (only activate does)"
        );
    }

    #[test]
    fn close_dialog_clears_dialog_without_arming_an_action() {
        // spec: TUI-26 - Esc/q/n dismisses the dialog without acting: the dialog is
        // cleared and no pending action / confirm modal is left behind.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::AvailableItem(_)));
        app.apply_intent(Intent::OpenDialog);
        assert!(app.dialog.is_some(), "dialog open before close");
        app.close_dialog();
        assert!(app.dialog.is_none(), "close_dialog clears the dialog");
        assert!(
            app.pending_action.is_none(),
            "dismissing must not set a pending action"
        );
        assert!(
            !app.modal_visible,
            "dismissing must not show the confirm modal"
        );
        assert!(
            app.pending_learn_ref.is_none(),
            "dismissing must not arm a learn preview"
        );
    }

    #[test]
    fn enter_on_kind_bucket_has_no_dialog_and_toggles_bucket() {
        // spec: TUI-26 - the fallback case for a kind bucket (not a group header):
        // Enter opens no dialog and instead toggles that bucket's collapsed state,
        // mirroring TUI-11. Distinguishes the kind-bucket branch from the group
        // branch already covered by enter_on_group_header_*.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        let idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::KindBucket { .. }))
            .expect("a kind bucket must be visible");
        app.selected = idx;
        let id = app.visible[idx].id.clone();
        assert!(
            !app.collapsed.contains(&id),
            "kind bucket starts expanded (not in collapsed set)"
        );
        app.apply_intent(Intent::OpenDialog);
        assert!(app.dialog.is_none(), "no dialog for a kind bucket");
        assert!(
            app.collapsed.contains(&id),
            "Enter on a kind bucket toggled it into the collapsed set"
        );
    }

    #[test]
    fn dialog_navigation_clamps_to_action_list() {
        // spec: TUI-26 - up/down move the highlighted action and clamp at the ends.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());
        select_node(&mut app, |n| matches!(n, TreeNode::Source(_)));
        app.apply_intent(Intent::OpenDialog);
        let n = app.dialog.as_ref().unwrap().actions.len();
        assert!(n >= 2, "source dialog has multiple actions");
        app.dialog_up(); // already at top: no-op
        assert_eq!(app.dialog.as_ref().unwrap().selected, 0);
        for _ in 0..n + 2 {
            app.dialog_down();
        }
        assert_eq!(
            app.dialog.as_ref().unwrap().selected,
            n - 1,
            "down clamps at the last action"
        );
    }

    // --- TUI-51: Enter on a DepChild jumps to the canonical item line ---

    /// Build a snapshot where `skill:review` depends on `agent:dev`, and both are
    /// installed. Returns the snapshot and the dep key ("agent:dev").
    fn make_dep_snapshot() -> Snapshot {
        Snapshot {
            installed: vec![
                SnapshotInstalled {
                    key: "skill:review".to_string(),
                    display_key: "skill:review".to_string(),
                    name: "review".to_string(),
                    source: "local/agents".to_string(),
                    kind: ItemKind::Skill,
                    commit: "abc12345".to_string(),
                    description: None,
                    deps: vec!["agent:dev".to_string()],
                    stale: false,
                    path: None,
                    recorded_hash: String::new(),
                    ignore: vec![],
                    profiles: vec![],
                    explicit: false,
                },
                SnapshotInstalled {
                    key: "agent:dev".to_string(),
                    display_key: "agent:dev".to_string(),
                    name: "dev".to_string(),
                    source: "local/agents".to_string(),
                    kind: ItemKind::Agent,
                    commit: "def67890".to_string(),
                    description: None,
                    deps: vec![],
                    stale: false,
                    path: None,
                    recorded_hash: String::new(),
                    ignore: vec![],
                    profiles: vec![],
                    explicit: false,
                },
            ],
            available: vec![],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: std::collections::HashMap::new(),
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        }
    }

    #[test]
    fn enter_on_dep_child_jumps_to_canonical_item_line() {
        // spec: TUI-51 - pressing Enter (OpenDialog) on a DepChild node moves the
        // cursor to the canonical InstalledItem line for that dependency, not the
        // dialog. The selected index must point at an InstalledItem with the dep key.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_dep_snapshot());

        // Expand the review item to show its dep child.
        let review_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
            .expect("review must be in the visible tree");
        app.selected = review_idx;
        app.apply_intent(Intent::ToggleExpand); // expand review -> shows DepChild

        // Find the DepChild node for agent:dev.
        let dep_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
            .expect("agent:dev dep child must be visible after expanding review");
        app.selected = dep_idx;

        // Press Enter (OpenDialog) on the dep child: must jump to canonical line.
        // spec: TUI-51 TUI-26
        app.apply_intent(Intent::OpenDialog);

        // No dialog should be open (it's a jump, not a dialog).
        assert!(
            app.dialog.is_none(),
            "Enter on a DepChild must NOT open a dialog (TUI-51)"
        );

        // The selected node must now be the canonical InstalledItem for agent:dev.
        let sel = &app.visible[app.selected];
        assert!(
            matches!(&sel.node, TreeNode::InstalledItem(i) if i.key == "agent:dev"),
            "cursor must land on the canonical InstalledItem for agent:dev: {:?}",
            sel.node
        );
    }

    #[test]
    fn enter_on_normal_installed_item_still_opens_dialog() {
        // spec: TUI-51 TUI-26 - Enter on a NORMAL item line (not a DepChild) must
        // still open the TUI-26 details dialog. This is the unchanged behavior that
        // TUI-51 must not break.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_snapshot());

        let item_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::InstalledItem(_)))
            .expect("installed item must be visible");
        app.selected = item_idx;
        app.apply_intent(Intent::OpenDialog);

        assert!(
            app.dialog.is_some(),
            "Enter on a normal InstalledItem must open the TUI-26 dialog"
        );
    }

    #[test]
    fn enter_on_dep_child_expands_collapsed_ancestors_to_reveal_target() {
        // spec: TUI-51 - when the canonical item line is hidden because its source
        // or kind bucket is in the `collapsed` set, Enter on a DepChild must expand
        // those ancestors (clear them from `collapsed`) so the target becomes visible.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_dep_snapshot());

        // Expand review to see the dep child.
        let review_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
            .expect("review must be visible");
        app.selected = review_idx;
        app.apply_intent(Intent::ToggleExpand);

        // Now collapse the agents kind-bucket (which contains agent:dev's canonical line).
        let agents_bucket_id = app
            .visible
            .iter()
            .find(|n| matches!(&n.node, TreeNode::KindBucket { kind, .. } if *kind == ItemKind::Agent))
            .map(|n| n.id.clone());
        if let Some(bucket_id) = agents_bucket_id {
            app.collapsed.insert(bucket_id);
            app.rebuild_tree();
        }

        // agent:dev's canonical line is now hidden; verify that.
        let canonical_hidden = !app
            .visible
            .iter()
            .any(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.key == "agent:dev"));
        assert!(
            canonical_hidden,
            "agent:dev canonical line must be hidden while agents bucket is collapsed"
        );

        // Find the dep child for agent:dev (still visible under review).
        let dep_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
            .expect("agent:dev dep child must still be visible");
        app.selected = dep_idx;

        // Enter on dep child: must reveal the canonical line by expanding ancestors.
        // spec: TUI-51
        app.apply_intent(Intent::OpenDialog);

        assert!(
            app.dialog.is_none(),
            "Enter on DepChild must not open a dialog"
        );
        // The canonical line must now be visible and selected.
        let sel = &app.visible[app.selected];
        assert!(
            matches!(&sel.node, TreeNode::InstalledItem(i) if i.key == "agent:dev"),
            "cursor must land on the canonical agent:dev InstalledItem after ancestor expansion: {:?}",
            sel.node
        );
    }

    /// Snapshot where an AVAILABLE skill depends on an INSTALLED agent. Used to
    /// exercise a cross-group jump (TUI-51): the dep child lives under Available,
    /// its canonical line under Installed.
    fn make_cross_group_dep_snapshot() -> Snapshot {
        Snapshot {
            installed: vec![SnapshotInstalled {
                key: "agent:dev".to_string(),
                display_key: "agent:dev".to_string(),
                name: "dev".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Agent,
                commit: "def67890".to_string(),
                description: None,
                deps: vec![],
                stale: false,
                path: None,
                recorded_hash: String::new(),
                ignore: vec![],
                profiles: vec![],
                explicit: false,
            }],
            available: vec![SnapshotAvailable {
                key: "skill:review".to_string(),
                display_key: "skill:review".to_string(),
                name: "review".to_string(),
                source: "local/agents".to_string(),
                kind: ItemKind::Skill,
                description: None,
                path: std::path::PathBuf::from("/fake/review"),
                deps: vec!["agent:dev".to_string()],
            }],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: std::collections::HashMap::new(),
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        }
    }

    #[test]
    fn node_actions_empty_for_dep_child() {
        // spec: TUI-50 TUI-51 - a DepChild is a graph view, not the item's
        // canonical line; it carries no install/forget action of its own (those
        // live on the canonical line the dep child jumps to). node_actions must
        // return an empty vec for it.
        let app = App::new(String::new(), None, None);
        let dep_node = TreeNode::DepChild(crate::tui::tree::DepChildInfo {
            key: "agent:dev".to_string(),
            name: "dev".to_string(),
            is_cycle: false,
        });
        assert!(
            app.node_actions(&dep_node).is_empty(),
            "a DepChild node must expose no actions of its own"
        );
        // A cycle dep child likewise has no actions.
        let cycle_node = TreeNode::DepChild(crate::tui::tree::DepChildInfo {
            key: "agent:dev".to_string(),
            name: "dev".to_string(),
            is_cycle: true,
        });
        assert!(
            app.node_actions(&cycle_node).is_empty(),
            "a cycle DepChild node must expose no actions of its own"
        );
    }

    /// Build a 3-deep installed chain review -> dev -> build, for exercising
    /// transitive dep-subtree expansion via the Expand/Collapse intents.
    fn make_transitive_dep_snapshot() -> Snapshot {
        Snapshot {
            installed: vec![
                SnapshotInstalled {
                    key: "skill:review".to_string(),
                    display_key: "skill:review".to_string(),
                    name: "review".to_string(),
                    source: "local/agents".to_string(),
                    kind: ItemKind::Skill,
                    commit: "aaaaaaaa".to_string(),
                    description: None,
                    deps: vec!["agent:dev".to_string()],
                    stale: false,
                    path: None,
                    recorded_hash: String::new(),
                    ignore: vec![],
                    profiles: vec![],
                    explicit: false,
                },
                SnapshotInstalled {
                    key: "agent:dev".to_string(),
                    display_key: "agent:dev".to_string(),
                    name: "dev".to_string(),
                    source: "local/agents".to_string(),
                    kind: ItemKind::Agent,
                    commit: "bbbbbbbb".to_string(),
                    description: None,
                    deps: vec!["skill:build".to_string()],
                    stale: false,
                    path: None,
                    recorded_hash: String::new(),
                    ignore: vec![],
                    profiles: vec![],
                    explicit: false,
                },
                SnapshotInstalled {
                    key: "skill:build".to_string(),
                    display_key: "skill:build".to_string(),
                    name: "build".to_string(),
                    source: "local/agents".to_string(),
                    kind: ItemKind::Skill,
                    commit: "cccccccc".to_string(),
                    description: None,
                    deps: vec![],
                    stale: false,
                    path: None,
                    recorded_hash: String::new(),
                    ignore: vec![],
                    profiles: vec![],
                    explicit: false,
                },
            ],
            available: vec![],
            unmanaged: vec![],
            source_names: vec!["local/agents".to_string()],
            suggestions: vec![],
            lobes: vec![],
            source_namespaces: std::collections::HashMap::new(),
            source_homes: std::collections::HashMap::new(),
            source_profiles: std::collections::HashMap::new(),
            hook_results: Vec::new(),
        }
    }

    #[test]
    fn expand_intent_on_dep_child_reveals_transitive_child() {
        // spec: TUI-50 TUI-11 - TUI-50 says expansion is on Space AND Left/Right.
        // The Right-arrow route is Intent::Expand. Applying Expand to a DepChild
        // node must reveal its own (transitive) dependency child, not just the
        // OpenDialog/Enter route.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_transitive_dep_snapshot());

        // Expand the review item via Expand intent (Right arrow).
        let review_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
            .expect("review must be visible");
        app.selected = review_idx;
        app.apply_intent(Intent::Expand);

        // agent:dev dep child must now be visible.
        let dev_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
            .expect("agent:dev dep child must appear after Expand on review");

        // Expand the dep child itself via Expand intent: its transitive dep
        // skill:build must appear.
        app.selected = dev_idx;
        app.apply_intent(Intent::Expand);
        assert!(
            app.visible
                .iter()
                .any(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:build")),
            "Expand on the agent:dev dep child must reveal its transitive dep skill:build: {:?}",
            app.visible.iter().map(|n| &n.label).collect::<Vec<_>>()
        );
    }

    #[test]
    fn collapse_intent_on_dep_child_hides_transitive_children() {
        // spec: TUI-50 TUI-11 - the Left-arrow route is Intent::Collapse. After a
        // dep child has been expanded to show its transitive children, Collapse on
        // it must hide them again (the dep-subtree honors the Left/Right routes,
        // not only Space/Enter).
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_transitive_dep_snapshot());

        let review_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
            .expect("review must be visible");
        app.selected = review_idx;
        app.apply_intent(Intent::ToggleExpand); // Space: expand review

        let dev_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
            .expect("agent:dev dep child must appear");
        app.selected = dev_idx;
        app.apply_intent(Intent::ToggleExpand); // Space: expand dep child

        assert!(
            app.visible
                .iter()
                .any(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:build")),
            "precondition: skill:build must be visible before collapse"
        );

        // Re-find the dev dep child (indices may shift) and Collapse it.
        let dev_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
            .expect("agent:dev dep child must still be visible");
        app.selected = dev_idx;
        app.apply_intent(Intent::Collapse);

        assert!(
            !app.visible
                .iter()
                .any(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:build")),
            "Collapse on the agent:dev dep child must hide its transitive dep skill:build: {:?}",
            app.visible.iter().map(|n| &n.label).collect::<Vec<_>>()
        );
        // The dep child itself remains visible (only its subtree was hidden).
        assert!(
            app.visible
                .iter()
                .any(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev")),
            "the dep child node itself must remain after collapsing its subtree"
        );
    }

    #[test]
    fn enter_on_dep_child_jumps_across_groups_to_installed_canonical() {
        // spec: TUI-51 - the dep child lives under an AVAILABLE item but its
        // canonical line is an INSTALLED item in a different top-level group. Enter
        // must still land the cursor on that canonical Installed line, no dialog.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_cross_group_dep_snapshot());

        // Expand the available review item to reveal its dep child.
        let review_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::AvailableItem(i) if i.name == "review"))
            .expect("available review must be visible");
        app.selected = review_idx;
        app.apply_intent(Intent::ToggleExpand);

        let dep_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
            .expect("agent:dev dep child must be visible under the available item");
        app.selected = dep_idx;
        app.apply_intent(Intent::OpenDialog);

        assert!(
            app.dialog.is_none(),
            "Enter on a DepChild must not open a dialog (cross-group jump)"
        );
        let sel = &app.visible[app.selected];
        assert!(
            matches!(&sel.node, TreeNode::InstalledItem(i) if i.key == "agent:dev"),
            "cursor must land on the canonical INSTALLED agent:dev across groups: {:?}",
            sel.node
        );
    }

    #[test]
    fn jump_to_canonical_that_is_itself_expanded_keeps_list_consistent() {
        // spec: TUI-51 TUI-50 - jumping to a dependency whose canonical line is
        // itself currently expanded-with-dep-children must land on that canonical
        // line without duplicating or corrupting the flattened list (each visible
        // id stays unique and the selection indexes a real row).
        // Chain: review -> dev -> build. Expand dev's canonical line first so it
        // shows its own dep child (build), then jump to dev from review's subtree.
        let mut app = App::new(String::new(), None, None);
        app.apply_snapshot(make_transitive_dep_snapshot());

        // Expand the canonical agent:dev line so it has a visible dep child.
        let dev_canon_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.key == "agent:dev"))
            .expect("canonical agent:dev must be visible");
        app.selected = dev_canon_idx;
        app.apply_intent(Intent::ToggleExpand);
        assert!(
            app.visible
                .iter()
                .any(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "skill:build")),
            "precondition: canonical dev expanded shows its dep child skill:build"
        );

        // Now expand review and jump from its agent:dev dep child.
        let review_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::InstalledItem(i) if i.name == "review"))
            .expect("review must be visible");
        app.selected = review_idx;
        app.apply_intent(Intent::ToggleExpand);

        let dep_idx = app
            .visible
            .iter()
            .position(|n| matches!(&n.node, TreeNode::DepChild(d) if d.key == "agent:dev"))
            .expect("agent:dev dep child under review must be visible");
        app.selected = dep_idx;
        app.apply_intent(Intent::OpenDialog);

        // Landed on the canonical dev line, no dialog.
        assert!(app.dialog.is_none(), "jump must not open a dialog");
        let sel = &app.visible[app.selected];
        assert!(
            matches!(&sel.node, TreeNode::InstalledItem(i) if i.key == "agent:dev"),
            "cursor must land on canonical agent:dev: {:?}",
            sel.node
        );

        // The flattened list must remain well-formed: every id is unique and the
        // selection is in range.
        assert!(
            app.selected < app.visible.len(),
            "selection must index a real visible row"
        );
        let mut ids: Vec<&String> = app.visible.iter().map(|n| &n.id).collect();
        let total = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(
            ids.len(),
            total,
            "no duplicate node ids in the flattened list after the jump"
        );
    }
}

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
mod tests;

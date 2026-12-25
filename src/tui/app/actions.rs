//! Per-node actions and the key handlers that arm them (learn, forget, sync, upgrade, meld, unmeld).

use super::*;

impl App {
    /// Return the actions available for `node`.  This is the single source of
    /// truth for prompt strings and learn-ref qualification; both the direct
    /// key-action paths (`initiate_*`) and the dialog builder (`open_dialog`,
    /// `source_dialog`) derive their actions from here.
    ///
    /// Returns an empty Vec for node types that carry no executable action
    /// (group headers, kind buckets, suggested sources, and installed groups).
    // spec: TUI-20 TUI-21 TUI-26
    pub(super) fn node_actions(&self, node: &TreeNode) -> Vec<ItemAction> {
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
    pub(super) fn arm(&mut self, a: ItemAction) {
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
    pub(super) fn initiate_learn(&mut self) {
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
    pub(super) fn initiate_forget(&mut self) {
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

    pub(super) fn initiate_sync(&mut self) {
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
    pub(super) fn is_actually_stale(it: &crate::tui::data::SnapshotInstalled) -> bool {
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
    pub(super) fn recompute_stale_items(&self) -> Vec<&crate::tui::data::SnapshotInstalled> {
        let Some(snap) = &self.last_snapshot else {
            return Vec::new();
        };
        snap.installed
            .iter()
            .filter(|it| Self::is_actually_stale(it))
            .collect()
    }

    pub(super) fn initiate_upgrade(&mut self) {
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

    pub(super) fn initiate_meld(&mut self) {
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

    pub(super) fn initiate_unmeld(&mut self) {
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

    /// Move the cursor to the item line for `target_key` (TUI-51), expanding
    /// whatever is collapsed when that is what hides it. An item of the selected
    /// row's source wins over another source's of the same key, since a
    /// dependency stays within its source (DEP-2). Returns false, with nothing
    /// changed, when the tree has no such line.
    // spec: TUI-51
    pub(super) fn jump_to_canonical_item(&mut self, target_key: &str) -> bool {
        let source = self.row_source(self.selected).map(str::to_string);
        if let Some(idx) = self.item_row(target_key, source.as_deref()) {
            self.selected = idx;
            return true;
        }
        let collapsed = std::mem::take(&mut self.collapsed);
        let groups = (self.installed_collapsed, self.available_collapsed);
        if collapsed.is_empty() && groups == (false, false) {
            return false;
        }
        (self.installed_collapsed, self.available_collapsed) = (false, false);
        self.rebuild_tree();
        if let Some(idx) = self.item_row(target_key, source.as_deref()) {
            self.selected = idx;
            return true;
        }
        self.collapsed = collapsed;
        (self.installed_collapsed, self.available_collapsed) = groups;
        self.rebuild_tree();
        false
    }

    /// The visible item line for `key`, preferring the one from `source`.
    fn item_row(&self, key: &str, source: Option<&str>) -> Option<usize> {
        let rows = || {
            self.visible
                .iter()
                .enumerate()
                .filter_map(|(i, n)| match &n.node {
                    TreeNode::InstalledItem(it) if it.key == key => Some((i, it.source.as_str())),
                    TreeNode::AvailableItem(it) if it.key == key => Some((i, it.source.as_str())),
                    _ => None,
                })
        };
        rows()
            .find(|(_, s)| Some(*s) == source)
            .or_else(|| rows().next())
            .map(|(i, _)| i)
    }
}

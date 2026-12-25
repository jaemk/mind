//! The item and source dialogs: building them, navigating them, and activating a choice.

use super::*;

impl App {
    /// Open the details-and-actions dialog for the focused node (TUI-26). On a
    /// source or item it builds a dialog; on a group header, kind bucket, or
    /// suggested source there is no dialog, so Enter falls back to the existing
    /// toggle/preview behavior (TUI-11/TUI-31). On a dependency child (TUI-50),
    /// Enter jumps to that dependency's canonical item line (TUI-51).
    // spec: TUI-26 TUI-51
    pub(super) fn open_dialog(&mut self) {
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
                self.set_error(format!(
                    "{key} is not in the tree; a search or filter may hide it"
                ));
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
    pub(super) fn source_dialog(&self, name: &str) -> Dialog {
        let (installed, available) = self.source_counts(name);

        // NS-1: effective prefix = consumer alias, else [source].namespace, else none.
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
        // spec: MKT-10
        if let Some(origin) = self
            .last_snapshot
            .as_ref()
            .and_then(|s| s.source_origins.get(name))
        {
            detail.push(format!("origin:    {origin}"));
        }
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
    pub(super) fn last_hook_line(&self, source: &str, item: Option<&str>) -> Option<String> {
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
    pub(super) fn item_profiles_line(&self, key: &str) -> Option<String> {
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
    pub(super) fn source_counts(&self, name: &str) -> (usize, usize) {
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
}

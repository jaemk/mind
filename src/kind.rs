//! [`ItemKind`]: the item kinds `mind` installs.

use crate::error::{MindError, Result};

/// The item kinds `mind` knows how to install.
///
/// Serialized as its lowercase name (`"agent"`, ...), the same spelling
/// [`ItemKind::parse`] accepts, so a persisted `item_kind` (STO-81) reads the
/// same as the `--kind` flag and the `kind =` key that set it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Skill,
    Agent,
    Rule,
    /// A harness slash command: a markdown file the harness offers as
    /// `/<name>` (commands.md CMD-1). An ordinary linked kind, shaped like an
    /// agent or rule: one file, named by its stem.
    Command,
    /// A harness workflow: a JavaScript file the harness loads from
    /// `workflows/` and offers to its `Workflow` tool (workflows.md WF-1). An
    /// ordinary linked kind, shaped like an agent or a command -- one file,
    /// named by its stem -- but with a `.js` extension rather than `.md`.
    Workflow,
    /// Helper tooling (scripts or a compiled binary) other items reference. A
    /// tool installs to the store but is not linked into an agent home by
    /// default: the harness does not discover it; items reach it by path token.
    Tool,
    /// A file or directory other items read (resources.md RES-1). Store-only
    /// like a tool, reached by `{{resources:name}}`, never linked.
    Resource,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Skill => "skill",
            ItemKind::Agent => "agent",
            ItemKind::Rule => "rule",
            ItemKind::Command => "command",
            ItemKind::Workflow => "workflow",
            ItemKind::Tool => "tool",
            ItemKind::Resource => "resource",
        }
    }

    /// Parse a kind from its lowercase string form.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "skill" => Some(ItemKind::Skill),
            "agent" => Some(ItemKind::Agent),
            "rule" => Some(ItemKind::Rule),
            "command" => Some(ItemKind::Command),
            "workflow" => Some(ItemKind::Workflow),
            "tool" => Some(ItemKind::Tool),
            "resource" => Some(ItemKind::Resource),
            _ => None,
        }
    }

    /// The plural directory name for this kind, used by the source-repo
    /// convention layout, the `~/.claude` link layout, and `~/.mind/store`
    /// (`skills`/`agents`/`rules`/`commands`/`tools`). The single source of truth for the
    /// kind-to-directory mapping; `from_dir` is its inverse.
    pub fn dir(self) -> &'static str {
        match self {
            ItemKind::Skill => "skills",
            ItemKind::Agent => "agents",
            ItemKind::Rule => "rules",
            ItemKind::Command => "commands",
            ItemKind::Workflow => "workflows",
            ItemKind::Tool => "tools",
            ItemKind::Resource => "resources",
        }
    }

    /// The kind for a plural directory name, the inverse of [`dir`](Self::dir).
    pub fn from_dir(s: &str) -> Option<Self> {
        match s {
            "skills" => Some(ItemKind::Skill),
            "agents" => Some(ItemKind::Agent),
            "rules" => Some(ItemKind::Rule),
            "commands" => Some(ItemKind::Command),
            "workflows" => Some(ItemKind::Workflow),
            "tools" => Some(ItemKind::Tool),
            "resources" => Some(ItemKind::Resource),
            _ => None,
        }
    }

    /// The kinds linked into an agent home: every kind except `Tool` and
    /// `Resource`, which are store-only and reached by reference (tooling.md
    /// TOOL-3, resources.md RES-6). Also the "all
    /// kinds" default for a lobe with no `kinds` filter (HARN-1).
    pub const LINKABLE: [ItemKind; 5] = [
        ItemKind::Skill,
        ItemKind::Agent,
        ItemKind::Rule,
        ItemKind::Command,
        ItemKind::Workflow,
    ];

    /// Every kind, in declaration order. The one list the user-facing kind
    /// wording is built from (NS-25), so a new variant shows up in messages.
    pub const ALL: [ItemKind; 7] = [
        ItemKind::Skill,
        ItemKind::Agent,
        ItemKind::Rule,
        ItemKind::Command,
        ItemKind::Workflow,
        ItemKind::Tool,
        ItemKind::Resource,
    ];

    /// "skill, agent, rule, command, workflow, tool, resource".
    pub fn word_list() -> String {
        Self::ALL
            .iter()
            .map(|k| k.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// "'skill:name', 'agent:name', ..." for every kind.
    pub fn ref_forms() -> String {
        Self::ALL
            .iter()
            .map(|k| format!("'{}:name'", k.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Parse a list of kind strings into [`ItemKind`]s, rejecting any unknown
    /// string with [`MindError::UnknownKind`]. Used by the config `kinds` filter
    /// (HARN-1) and the harness presets (HARN-4).
    pub fn parse_kinds(strs: &[String]) -> Result<Vec<ItemKind>> {
        strs.iter()
            .map(|s| ItemKind::parse(s).ok_or_else(|| MindError::UnknownKind { kind: s.clone() }))
            .collect()
    }
}

impl std::fmt::Display for ItemKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `command` is a full item kind: it parses, names itself, maps to the
    /// `commands/` directory both ways, and is linked into agent homes.
    #[test]
    fn command_is_a_linked_item_kind() {
        // spec: CMD-1 CMD-4
        assert_eq!(ItemKind::parse("command"), Some(ItemKind::Command));
        assert_eq!(ItemKind::Command.as_str(), "command");
        assert_eq!(ItemKind::Command.dir(), "commands");
        assert_eq!(ItemKind::from_dir("commands"), Some(ItemKind::Command));
        assert!(
            ItemKind::LINKABLE.contains(&ItemKind::Command),
            "a command is discovered by the harness, so it links into agent homes"
        );
        assert!(
            !ItemKind::LINKABLE.contains(&ItemKind::Tool),
            "a tool stays store-only (TOOL-3)"
        );
        // The kinds filter a lobe may carry accepts it by name (HARN-1).
        assert_eq!(
            ItemKind::parse_kinds(&["command".to_string()]).unwrap(),
            vec![ItemKind::Command]
        );
    }

    /// `workflow` is a full item kind on the same terms: it parses, names
    /// itself, maps to the `workflows/` directory both ways, and is linked into
    /// agent homes (the harness discovers it, unlike a tool).
    #[test]
    fn workflow_is_a_linked_item_kind() {
        // spec: WF-1 WF-6
        assert_eq!(ItemKind::parse("workflow"), Some(ItemKind::Workflow));
        assert_eq!(ItemKind::Workflow.as_str(), "workflow");
        assert_eq!(ItemKind::Workflow.dir(), "workflows");
        assert_eq!(ItemKind::from_dir("workflows"), Some(ItemKind::Workflow));
        assert!(
            ItemKind::LINKABLE.contains(&ItemKind::Workflow),
            "the harness reads workflows out of the agent home, so the kind links"
        );
        // The kinds filter a lobe may carry accepts it by name (HARN-1, WF-12).
        assert_eq!(
            ItemKind::parse_kinds(&["workflow".to_string()]).unwrap(),
            vec![ItemKind::Workflow]
        );
        // The serialized form round-trips, so a persisted `item_kind` (STO-81)
        // reads back as the same kind.
        let json = serde_json::to_string(&ItemKind::Workflow).unwrap();
        assert_eq!(json, "\"workflow\"");
        assert_eq!(
            serde_json::from_str::<ItemKind>(&json).unwrap(),
            ItemKind::Workflow
        );
    }

    // HARN-1: parse_kinds rejects the first unknown string with UnknownKind and
    // accepts a well-formed list in order.
    #[test]
    fn parse_kinds_accepts_known_rejects_unknown() {
        // spec: HARN-1
        let ok = ItemKind::parse_kinds(&["skill".into(), "agent".into(), "rule".into()]).unwrap();
        assert_eq!(ok, vec![ItemKind::Skill, ItemKind::Agent, ItemKind::Rule]);

        let err = ItemKind::parse_kinds(&["skill".into(), "wizard".into()]).unwrap_err();
        assert!(
            matches!(err, MindError::UnknownKind { ref kind } if kind == "wizard"),
            "the first unknown kind must surface as UnknownKind: {err:?}"
        );
    }
}

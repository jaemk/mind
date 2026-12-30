//! The component paths a `plugin.json` or a marketplace entry declares.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::kind::ItemKind;

/// One place a manifest gives for components of a kind: a file, a skill's
/// directory, or a directory of components. `path` is relative to the plugin
/// root and as written: the scan checks it before it reads anything there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentPath {
    pub path: String,
    /// The name a `commands` map gives the command at `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The description such a map gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The component paths of one manifest, by kind. `None` is a key the manifest
/// does not have; an empty list is one that names nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentPaths {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skills: Option<Vec<ComponentPath>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agents: Option<Vec<ComponentPath>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commands: Option<Vec<ComponentPath>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflows: Option<Vec<ComponentPath>>,
}

impl ComponentPaths {
    /// The paths among the keys of a `plugin.json` or a marketplace entry. A
    /// value of another shape is a path that names nothing, so it is reported
    /// like one, but for a map where none can be ([`refused_maps`]).
    // spec: MKT-26
    pub fn from_keys(keys: &Map<String, Value>) -> ComponentPaths {
        let paths = |key| declared_value(keys, key).and_then(paths_in);
        ComponentPaths {
            skills: paths("skills"),
            agents: paths("agents"),
            commands: match declared_value(keys, "commands") {
                Some(Value::Object(map)) => {
                    Some(map.iter().filter_map(|(k, v)| named_path(k, v)).collect())
                }
                _ => paths("commands"),
            },
            workflows: paths("workflows"),
        }
    }

    /// The paths declared for `kind`, `None` when the manifest has no such key.
    pub fn of(&self, kind: ItemKind) -> Option<&[ComponentPath]> {
        match kind {
            ItemKind::Skill => self.skills.as_deref(),
            ItemKind::Agent => self.agents.as_deref(),
            ItemKind::Command => self.commands.as_deref(),
            ItemKind::Workflow => self.workflows.as_deref(),
            ItemKind::Rule | ItemKind::Tool | ItemKind::Resource => None,
        }
    }

    /// These paths, or `None` when the manifest has no component key.
    pub fn declared(self) -> Option<ComponentPaths> {
        (self != ComponentPaths::default()).then_some(self)
    }
}

/// The value of a component key, which can be under `experimental`.
fn declared_value<'a>(keys: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    keys.get(key).or_else(|| keys.get("experimental")?.get(key))
}

/// The paths in the value of a component key: one string, or a list.
fn paths_in(value: &Value) -> Option<Vec<ComponentPath>> {
    match value {
        Value::Null => None,
        Value::Array(values) => Some(values.iter().map(path_in).collect()),
        Value::Object(_) => Some(Vec::new()),
        value => Some(vec![path_in(value)]),
    }
}

/// The keys that hold a map although only `commands` can, as in Claude. They
/// name no component.
// spec: MKT-26
pub fn refused_maps(keys: &Map<String, Value>) -> impl Iterator<Item = &'static str> {
    ["skills", "agents", "workflows"]
        .into_iter()
        .filter(|key| declared_value(keys, key).is_some_and(Value::is_object))
}

fn path_in(value: &Value) -> ComponentPath {
    ComponentPath {
        path: match value {
            Value::String(path) => path.clone(),
            other => other.to_string(),
        },
        name: None,
        description: None,
    }
}

/// The command `name` of a `commands` map, `None` when its text is in the
/// manifest instead of a file ([`inline_commands`]).
fn named_path(name: &str, value: &Value) -> Option<ComponentPath> {
    if is_inline(value) {
        return None;
    }
    Some(ComponentPath {
        name: Some(name.to_string()),
        description: value
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        ..path_in(value.get("source").unwrap_or(value))
    })
}

fn is_inline(command: &Value) -> bool {
    command.get("source").is_none() && command.get("content").is_some()
}

/// The names of the commands whose text a `commands` map holds itself.
// spec: MKT-4
pub fn inline_commands(keys: &Map<String, Value>) -> impl Iterator<Item = &String> {
    keys.get("commands")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, command)| is_inline(command))
        .map(|(name, _)| name)
}

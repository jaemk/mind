# marketplace-plugin

A single-plugin fixture for testing `mind`'s Claude plugin manifest support (MKT-1..6).

Layout mirrors a real Claude plugin:
- `.claude-plugin/plugin.json` - plugin name (`acme-tools`), version, description,
  and the directories its workflows are in (see below)
- `skills/greet/SKILL.md` - a skill; installs as `acme-tools:greet` by default
- `agents/helper.md` - an agent; installs as `helper` (bare frontmatter name, NS-40)
- `commands/hello.md` - a command; installs as `acme-tools:hello` (MKT-18)
- `workflows/deploy.js` - a workflow; installs as `acme-tools:deploy` (WF-40). Its
  `meta.name` is the `{{ns:deploy}}` token, so it expands to the same
  `acme-tools:deploy` the harness would name a plugin workflow (WF-42). The token
  only resolves when the plugin is consumed through mind; a plugin also installed
  natively by the harness should keep a literal `meta.name`.
- `elsewhere/workflows/release.js` - a second workflow, in the other directory the
  manifest's `workflows` key lists; installs as `acme-tools:release`
- `hooks/hooks.json` - a hook, an unsupported component; `mind` reports how many
  it skips (MKT-4)

The manifest's `workflows` key replaces the conventional `workflows/` directory
(WF-41, MKT-26), so it lists `./workflows` beside `./elsewhere/workflows`. Without
it `deploy` would not be offered.

Used by `Sandbox::from_example("marketplace-plugin")` in `tests/cli/`.

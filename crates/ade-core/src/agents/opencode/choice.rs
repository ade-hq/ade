//! Which model an OpenCode launch names, and what ADE switches off for it (adapters.md 6.8).
//!
//! The rule: the person's text never goes to a model that they did not choose and that their
//! settings do not name. OpenCode by itself breaks it in several places, where it takes the first
//! model it has listed, and without a sign-in that is a free one of its own.

use std::io;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    accounts,
    homes::jsonc,
    wire::agents::{AdapterBinding, AdapterModelChange},
};

/// OpenCode's own providers. Their free models need no sign-in.
const OWN_PROVIDERS: [&str; 2] = ["opencode", "opencode-go"];
/// Tools that are off in every launch. 2.5.1's `classify` hands text to a model it picks, and no
/// setting names that model; 2.4.1 has no such plugin and passes over the line. The artifact tools
/// publish files, 2.4.1 without a question and 2.5.1 without one under full access.
const ALWAYS_OUT: [&str; 2] = ["-opencode.tool.classify", "-opencode.tool.artifact"];
/// The tools that pick a model unless their setting names one.
const MEDIA: [(&str, &str, &str); 2] = [
    ("image_generate", "image", "opencode.tool.image-generate"),
    ("video_generate", "video", "opencode.tool.video-generate"),
];

/// A model as a session, an agent or the settings name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Model {
    /// `provider/model`, as the person writes it. The model's own part can hold more slashes.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

impl Model {
    fn new(name: String, variant: Option<&str>) -> Option<Self> {
        let (provider, id) = name.split_once('/')?;
        if provider.is_empty() || id.is_empty() {
            return None;
        }
        Some(Self {
            // OpenCode's name for no variant.
            variant: variant
                .filter(|variant| *variant != "default")
                .map(str::to_owned),
            name,
        })
    }

    /// The person's choice in ADE.
    pub(crate) fn picked(model: Option<&str>, variant: Option<&str>) -> io::Result<Option<Self>> {
        match model {
            None if variant.is_none() => Ok(None),
            _ => model
                .and_then(|model| Self::new(model.into(), variant))
                .map(Some)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Choose an OpenCode provider/model before setting a variant",
                    )
                }),
        }
    }

    /// Sessions, agents and the model list call the model's own part `id`, the settings `model`.
    /// In a file as the person writes it, a model is one text.
    pub(crate) fn read(value: &Value) -> Option<Self> {
        if let Some(text) = value.as_str() {
            let mut parts = text.splitn(2, '#');
            return Self::new(parts.next()?.into(), parts.next());
        }
        let provider = value["providerID"].as_str()?;
        let id = value["id"].as_str().or_else(|| value["model"].as_str())?;
        Self::new(format!("{provider}/{id}"), value["variant"].as_str())
    }

    /// As the server's session routes take it.
    pub(crate) fn selection(&self) -> Value {
        let (provider, id) = self.name.split_once('/').unwrap_or_default();
        let mut selection = json!({"providerID": provider, "id": id});
        if let Some(variant) = &self.variant {
            selection["variant"] = json!(variant);
        }
        selection
    }

    /// As a settings file takes it.
    fn setting(&self) -> String {
        self.variant.as_ref().map_or_else(
            || self.name.clone(),
            |variant| format!("{}#{variant}", self.name),
        )
    }

    /// One of OpenCode's own.
    pub(crate) fn own(&self) -> bool {
        self.name
            .split_once('/')
            .is_some_and(|(provider, _)| OWN_PROVIDERS.contains(&provider))
    }

    pub(crate) fn listed(&self, models: &[Value]) -> bool {
        models
            .iter()
            .filter_map(Self::read)
            .any(|listed| listed.name == self.name)
    }

    /// What the role says when its session ran on another model before this launch.
    pub(crate) fn change(&self, before: &Self, picked: bool) -> Option<AdapterModelChange> {
        if self.name == before.name {
            return None;
        }
        Some(AdapterModelChange {
            model: accounts::model_id(&self.name)?,
            before: accounts::model_id(&before.name)?,
            picked,
        })
    }

    /// Show the session's model where the tab shows the role's. The stored choice stays.
    pub(crate) fn show(&self, binding: &mut AdapterBinding) {
        if let Some(name) = accounts::model_id(&self.name) {
            binding.model = Some(name);
            binding.effort = self
                .variant
                .clone()
                .filter(|variant| accounts::valid_effort(variant));
        }
    }
}

/// The person's settings, without ADE's own file.
pub(crate) struct Settings {
    /// The settings files and what they name, from the weakest to the strongest.
    pub entries: Vec<Value>,
    /// The first one is the agent a new session gets.
    pub agents: Vec<Value>,
}

/// A tool that makes images or video.
pub(crate) struct Media {
    setting: &'static str,
    /// The type of its models.
    pub kind: &'static str,
    plugin: &'static str,
    /// The model its setting names.
    pub model: Option<Model>,
}

/// What OpenCode takes only when it starts.
pub(crate) struct Switches {
    /// OpenCode's own free models stay on: the person chose one or set one.
    pub free: bool,
    /// The settings of the tools that stay off: nothing names their model.
    off: Vec<&'static str>,
    /// The person's pick, for what they start inside the client: a project's file can name another
    /// model, and one that is gone at that.
    model: Option<String>,
}

/// What the launch goes by, read from its own server.
pub(crate) struct Choice {
    pub model: Model,
    /// ADE's own settings file names the model too.
    named: bool,
    /// And the title's.
    title: bool,
    /// Plugins of the tools whose named model is not there: they would pick another one.
    out: Vec<&'static str>,
}

/// What the server says once it has read ADE's own settings file again.
pub(crate) struct Seen {
    /// ADE's own file as the server read it.
    pub own: Value,
    /// All the settings, that file included.
    pub all: Settings,
    /// The model a new session gets by the settings.
    pub default: Value,
    pub plugins: Vec<Value>,
}

impl Settings {
    fn documents(&self) -> impl DoubleEndedIterator<Item = &Value> {
        self.entries
            .iter()
            .filter(|entry| entry["type"] == "document")
            .map(|entry| &entry["info"])
    }

    /// The model the strongest file with a `model` names, as OpenCode reads it.
    pub(crate) fn preset(&self) -> Option<Model> {
        self.documents()
            .rev()
            .map(|info| &info["model"])
            .find(|model| !model.is_null())
            .and_then(Model::read)
    }

    pub(crate) fn media(&self) -> [Media; 2] {
        MEDIA.map(|(setting, kind, plugin)| Media {
            setting,
            kind,
            plugin,
            model: self
                .documents()
                .rev()
                .map(|info| &info["experimental"][setting])
                .find(|value| !value.is_null())
                .and_then(|value| Model::read(&value["model"])),
        })
    }

    /// Whether anything the person set runs on a model of OpenCode's own.
    fn sets_own_model(&self) -> bool {
        let commands = self.documents().filter_map(|info| {
            Some(
                info["commands"]
                    .as_object()?
                    .values()
                    .map(|command| &command["model"]),
            )
        });
        self.agents
            .iter()
            .map(|agent| &agent["model"])
            .chain(commands.flatten())
            .filter_map(Model::read)
            .chain(self.preset())
            .chain(self.media().into_iter().filter_map(|media| media.model))
            .any(|model| model.own())
    }

    pub(crate) fn switches(&self, pick: Option<&Model>) -> Switches {
        Switches {
            free: pick.is_some_and(Model::own) || self.sets_own_model(),
            off: self
                .media()
                .into_iter()
                .filter(|media| media.model.is_none())
                .map(|media| media.setting)
                .collect(),
            model: pick.map(Model::setting),
        }
    }

    /// The agent that names conversations. The person can have switched it off, and a model for
    /// it would bring it back.
    fn title(&self) -> Option<&Value> {
        self.agents.iter().find(|agent| agent["id"] == "title")
    }

    /// The model this launch goes by: the person's pick, and else what the settings give a new
    /// session. `None` when neither names one. The model of a session that goes on is not asked:
    /// the client may have put it there by itself.
    pub(crate) fn choose(&self, pick: Option<Model>) -> Option<Choice> {
        let preset = self.preset();
        // For what the person starts inside the client: a new session, another agent.
        let named = pick.is_some() || preset.is_none();
        let model = pick
            .or_else(|| Model::read(&self.agents.first()?["model"]))
            .or(preset)?;
        Some(Choice {
            model,
            named,
            // Without one, OpenCode names conversations with the provider's small model.
            title: self
                .title()
                .is_some_and(|title| Model::read(&title["model"]).is_none()),
            out: Vec::new(),
        })
    }
}

impl Switches {
    /// Put the pick and what is off into `content`, the strongest settings of the person's
    /// environment: a project's file is stronger than ADE's own, and could name another model or
    /// turn a tool back on without one. Returns the content to pass.
    pub(crate) fn write(&self, settings: &mut Map<String, Value>, content: &str) -> Option<String> {
        let off = || {
            self.off
                .iter()
                .map(|setting| ((*setting).to_owned(), json!(false)))
        };
        let written = with(content, |own| {
            let mut experimental = own["experimental"].as_object().cloned().unwrap_or_default();
            experimental.extend(off());
            let mut plugins = own["plugins"].as_array().cloned().unwrap_or_default();
            plugins.extend(ALWAYS_OUT.map(Value::from));
            // The server that leads the account's scheduler runs what is due in any project, and
            // ADE ends that server with its tab.
            let mut set =
                json!({"automations": false, "experimental": experimental, "plugins": plugins});
            if let Some(model) = &self.model {
                set["model"] = json!(model);
            }
            set
        });
        if written.is_none() {
            // What ADE cannot read it does not change. OpenCode mostly cannot read it either. The
            // pick is in ADE's file anyway.
            settings.insert("automations".into(), json!(false));
            settings.insert("experimental".into(), off().collect());
            for plugin in ALWAYS_OUT {
                take_out(settings, plugin.into());
            }
        }
        written
    }
}

impl Choice {
    /// Take a tool out whose named model the server does not have.
    pub(crate) fn without(&mut self, media: &Media) {
        self.out.push(media.plugin);
    }

    /// Put the choice into ADE's own settings file.
    pub(crate) fn write(&self, settings: &mut Map<String, Value>) {
        if self.named {
            settings.insert("model".into(), json!(self.model.setting()));
        }
        if self.title {
            let title = json!({"title": {"model": self.model.name}});
            settings.insert("agents".into(), title);
        }
        for plugin in &self.out {
            take_out(settings, format!("-{plugin}"));
        }
    }

    /// Whether the server has read that file: it shows the model and the title's model.
    pub(crate) fn taken(&self, seen: &Seen) -> bool {
        let named = !self.named || Model::read(&seen.own["model"]).as_ref() == Some(&self.model);
        let title = !self.title
            || seen
                .all
                .title()
                .and_then(|title| Model::read(&title["model"]))
                .is_some_and(|model| model.name == self.model.name);
        let gone = |out: &&str| !seen.plugins.iter().any(|plugin| plugin["id"] == **out);
        named && title && self.out.iter().all(gone)
    }

    /// The model the strongest file names, while the server would give a new session another one.
    /// It does so when the named one is not there.
    pub(crate) fn astray(&self, seen: &Seen) -> Option<Model> {
        let named = seen.all.preset().unwrap_or_else(|| self.model.clone());
        let given = Model::read(&seen.default).is_some_and(|model| model.name == named.name);
        (!given).then_some(named)
    }
}

fn take_out(settings: &mut Map<String, Value>, plugin: String) {
    let plugins = settings.entry("plugins").or_insert_with(|| json!([]));
    if let Some(plugins) = plugins.as_array_mut() {
        plugins.push(plugin.into());
    }
}

/// The person's settings text with other values for some of its names, and all the rest as it is.
fn with(content: &str, change: impl FnOnce(&Value) -> Value) -> Option<String> {
    let own = jsonc::parse(content.as_bytes()).filter(Value::is_object)?;
    jsonc::append(content, change(&own).as_object()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Model {
        Model::new(name.into(), None).unwrap()
    }

    fn document(info: Value) -> Value {
        json!({"type": "document", "info": info})
    }

    fn settings(entries: Vec<Value>, agents: Vec<Value>) -> Settings {
        Settings { entries, agents }
    }

    fn preset(name: &str) -> Value {
        let (provider, id) = name.split_once('/').unwrap();
        document(json!({"model": {"providerID": provider, "model": id}}))
    }

    #[test]
    fn the_pick_comes_first_then_the_settings_and_nothing_else_does() {
        let build = json!({"id": "build", "model": {"providerID": "standin", "id": "agent"}});
        let plain = json!({"id": "build"});
        let files = || {
            vec![
                preset("standin/global"),
                json!({"type": "directory", "path": "/made/up"}),
                preset("standin/project"),
                document(json!({"share": "manual"})),
            ]
        };
        for (entries, agent, pick, expected) in [
            (files(), &build, Some("standin/pick"), "standin/pick"),
            (files(), &build, None, "standin/agent"),
            (files(), &plain, None, "standin/project"),
            (vec![], &plain, Some("standin/a/b"), "standin/a/b"),
        ] {
            let choice = settings(entries, vec![agent.clone()])
                .choose(pick.map(model))
                .unwrap();
            assert_eq!(choice.model.name, expected);
        }
        assert!(settings(vec![], vec![plain]).choose(None).is_none());
    }

    #[test]
    fn ades_file_names_a_model_only_where_the_person_named_none_or_picked_one() {
        let written = |entries, agents, pick: Option<&str>| {
            let mut file = Map::new();
            settings(entries, agents)
                .choose(pick.map(model))
                .unwrap()
                .write(&mut file);
            Value::Object(file)
        };
        let build = json!({"id": "build", "model": {"providerID": "standin", "id": "agent"}});
        let title = json!({"id": "title", "model": {"providerID": "standin", "id": "small"}});
        let plain = || vec![json!({"id": "build"}), json!({"id": "title"})];
        let named = |name: &str| json!({"title": {"model": name}});
        assert_eq!(
            written(vec![preset("standin/preset")], plain(), None),
            json!({"agents": named("standin/preset")})
        );
        assert_eq!(
            written(
                vec![preset("standin/preset")],
                plain(),
                Some("standin/pick")
            ),
            json!({"model": "standin/pick", "agents": named("standin/pick")})
        );
        assert_eq!(
            written(vec![], vec![build.clone(), json!({"id": "title"})], None),
            json!({"model": "standin/agent", "agents": named("standin/agent")})
        );
        // Titles the person switched off stay off: a model would bring their agent back.
        assert_eq!(
            written(vec![], vec![build.clone()], None),
            json!({"model": "standin/agent"})
        );
        // The person's own model for the titles stays.
        assert_eq!(
            written(vec![preset("standin/preset")], vec![build, title], None),
            json!({})
        );
    }

    #[test]
    fn a_variant_goes_with_the_model_but_not_to_the_titles() {
        let pick = Model::picked(Some("standin/pick"), Some("deep")).unwrap();
        let choice = settings(vec![], vec![json!({"id": "title"})])
            .choose(pick)
            .unwrap();
        assert_eq!(
            choice.model.selection(),
            json!({"providerID": "standin", "id": "pick", "variant": "deep"})
        );
        let mut file = Map::new();
        choice.write(&mut file);
        assert_eq!(file["model"], "standin/pick#deep");
        assert_eq!(file["agents"]["title"]["model"], "standin/pick");
        for (name, variant) in [
            (None, Some("deep")),
            (Some("pick"), None),
            (Some("/x"), None),
        ] {
            assert!(Model::picked(name, variant).is_err(), "{name:?}");
        }
        assert_eq!(Model::picked(None, None).unwrap(), None);
        // A settings file and a server's answer say the same in their own ways.
        let read = Model::read(&json!("standin/pick#deep"));
        assert_eq!(read, Model::read(&choice.model.selection()));
    }

    #[test]
    fn free_models_stay_on_only_for_a_person_who_named_one() {
        let named = json!({"providerID": "opencode", "model": "made-up-free"});
        let agent =
            json!({"id": "side", "model": {"providerID": "opencode", "id": "made-up-free"}});
        let paid = || preset("standin/preset");
        for (entries, agents, pick, free) in [
            (vec![paid()], vec![], None, false),
            (vec![paid()], vec![], Some("standin/pick"), false),
            (vec![paid()], vec![], Some("opencode/made-up-free"), true),
            (vec![document(json!({"model": named}))], vec![], None, true),
            (
                vec![paid()],
                vec![json!({"id": "build"}), agent],
                None,
                true,
            ),
            (
                vec![
                    paid(),
                    document(json!({"commands": {"ask": {"model": named}}})),
                ],
                vec![],
                None,
                true,
            ),
        ] {
            let switches = settings(entries, agents).switches(pick.map(model).as_ref());
            assert_eq!(switches.free, free, "{pick:?}");
        }
    }

    #[test]
    fn a_media_tool_goes_by_the_strongest_setting_and_by_its_own_model() {
        let image = json!({"model": {"providerID": "standin", "model": "painter"}});
        let named = |entries| {
            settings(entries, vec![])
                .media()
                .map(|media| media.model.map(|model| model.name))
        };
        let global = document(json!({"experimental": {"image_generate": image}}));
        assert_eq!(named(vec![]), [None, None]);
        // Another file with other experimental settings hides nothing.
        let other = document(json!({"experimental": {"subagent_depth": 2}}));
        assert_eq!(
            named(vec![global.clone(), other]),
            [Some("standin/painter".into()), None]
        );
        let on = document(json!({"experimental": {"image_generate": true}}));
        assert_eq!(named(vec![global, on]), [None, None]);
    }

    #[test]
    fn what_is_off_stands_above_the_project_and_beside_the_persons_own_content() {
        let mut file = Map::new();
        let content = settings(vec![preset("standin/preset")], vec![])
            .switches(None)
            .write(&mut file, "{}")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&content).unwrap(),
            json!({
                "automations": false,
                "experimental": {"image_generate": false, "video_generate": false},
                "plugins": ALWAYS_OUT,
            })
        );

        let own = r#"{
          // The later rule wins, so the order counts.
          "permission": {"shell": {"*": "ask", "git *": "allow", "a *": "deny"}},
          "experimental": {"subagent_depth": 2, "video_generate": true},
          "plugins": ["made-up-plugin",],
          "automations": true,
          "username": "{env:MADE_UP}",
        }"#;
        let painter = json!({"image_generate": {"model": "standin/painter"}});
        let content = settings(vec![document(json!({"experimental": painter}))], vec![])
            .switches(None)
            .write(&mut file, own)
            .unwrap();
        assert!(
            content.contains(r#"{"*": "ask", "git *": "allow", "a *": "deny"}"#),
            "{content}"
        );
        let content: Value = serde_json::from_str(&content).unwrap();
        assert_eq!(content["username"], "{env:MADE_UP}");
        let [classify, artifact] = ALWAYS_OUT;
        assert_eq!(
            content["plugins"],
            json!(["made-up-plugin", classify, artifact])
        );
        assert_eq!(content["automations"], false);
        assert_eq!(
            content["experimental"],
            json!({"subagent_depth": 2, "video_generate": false})
        );
        assert_eq!(content.get("model"), None);
        assert_eq!(file, Map::new());
    }

    #[test]
    fn a_pick_stands_above_the_model_a_file_or_the_persons_content_names() {
        let pick = Model::picked(Some("standin/pick"), Some("deep")).unwrap();
        let switches = settings(vec![preset("standin/project")], vec![]).switches(pick.as_ref());
        for own in [
            "{}",
            r#"{"model": "standin/content", "username": "made-up"}"#,
        ] {
            let mut file = Map::new();
            let content = switches.write(&mut file, own).unwrap();
            let content = jsonc::parse(content.as_bytes()).unwrap();
            assert_eq!(content["model"], "standin/pick#deep", "{own}");
            assert_eq!(
                content["username"],
                jsonc::parse(own.as_bytes()).unwrap()["username"]
            );
            assert_eq!(file, Map::new());
        }
    }

    #[test]
    fn content_ade_cannot_read_stays_and_ades_file_holds_what_is_off() {
        let switches = settings(vec![preset("standin/preset")], vec![]).switches(None);
        for content in ["{\"open", "[]", "{\"depth\": {env:MADE_UP}}"] {
            let mut file = Map::from_iter([("plugins".into(), json!(["/made/up"]))]);
            assert_eq!(switches.write(&mut file, content), None);
            let [classify, artifact] = ALWAYS_OUT;
            assert_eq!(file["plugins"], json!(["/made/up", classify, artifact]));
            assert_eq!(file["automations"], false);
            assert_eq!(file["experimental"]["image_generate"], false);
        }
    }

    #[test]
    fn the_server_goes_by_ades_file_once_it_shows_both_models_and_no_tool_without_its_model() {
        let mut choice = settings(vec![], vec![json!({"id": "title"})])
            .choose(Some(model("standin/pick")))
            .unwrap();
        let painter = json!({"image_generate": {"model": "standin/absent"}});
        let [image, _] = settings(vec![document(json!({"experimental": painter}))], vec![]).media();
        choice.without(&image);
        let mut file = Map::from_iter([("plugins".into(), json!(["/made/up"]))]);
        choice.write(&mut file);
        assert_eq!(
            Value::Object(file),
            json!({
                "model": "standin/pick",
                "agents": {"title": {"model": "standin/pick"}},
                "plugins": ["/made/up", "-opencode.tool.image-generate"],
            })
        );

        let pick = model("standin/pick").selection();
        let other = model("standin/other").selection();
        let title = |model: &Value| json!({"id": "title", "model": model});
        let painting = "opencode.tool.image-generate";
        // By turns: ADE's file as read, a stronger one, the default, the title's model, a plugin
        // that is there; then whether ADE's file is read, and the named model that a new session
        // would not get.
        let by_other = Some("standin/other");
        for (own, stronger, default, titled, plugin, taken, astray) in [
            (&pick, None, &pick, &pick, "made-up", true, None),
            // An organization's file is above the pick. Its model counts, and must be there.
            (&pick, by_other, &other, &pick, "made-up", true, None),
            (&pick, by_other, &pick, &pick, "made-up", true, by_other),
            (
                &pick,
                None,
                &other,
                &pick,
                "made-up",
                true,
                Some("standin/pick"),
            ),
            (
                &pick,
                None,
                &Value::Null,
                &pick,
                "made-up",
                true,
                Some("standin/pick"),
            ),
            (&Value::Null, None, &pick, &pick, "made-up", false, None),
            (&pick, None, &pick, &other, "made-up", false, None),
            (&pick, None, &pick, &Value::Null, "made-up", false, None),
            (&pick, None, &pick, &pick, painting, false, None),
        ] {
            let case = format!("{own} {stronger:?} {default} {titled} {plugin}");
            let own = json!({"model": own});
            let entries = std::iter::once(document(own.clone()))
                .chain(stronger.map(preset))
                .collect();
            let seen = Seen {
                own,
                all: settings(entries, vec![json!({"id": "build"}), title(titled)]),
                default: default.clone(),
                plugins: vec![json!({"id": plugin})],
            };
            assert_eq!(choice.taken(&seen), taken, "{case}");
            let named = choice.astray(&seen).map(|model| model.name);
            assert_eq!(named.as_deref(), astray, "{case}");
        }
    }

    #[test]
    fn a_session_that_goes_on_with_another_model_says_which_and_by_whom() {
        let preset = model("standin/preset");
        let deep = Model::picked(Some("standin/preset"), Some("deep"))
            .unwrap()
            .unwrap();
        // The same model with another variant is the same model.
        assert_eq!(preset.change(&deep, true), None);
        let change = preset.change(&model("standin/other"), false).unwrap();
        assert_eq!(
            serde_json::to_value(change).unwrap(),
            json!({"model": "standin/preset", "before": "standin/other", "picked": false})
        );
    }
}

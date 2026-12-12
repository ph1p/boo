//! The form's editable draft of one rule.

use super::*;

/// What a rule does, as the form offers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftKind {
    #[default]
    Profile,
    Actions,
}

impl DraftKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Profile => "Use a profile",
            Self::Actions => "Run actions",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Notify,
    MarkTab,
    Run,
    SendText,
    OpenLink,
}

impl ActionKind {
    pub const ALL: [Self; 5] = [Self::Notify, Self::MarkTab, Self::Run, Self::SendText, Self::OpenLink];

    pub fn raw(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::MarkTab => "markTab",
            Self::Run => "run",
            Self::SendText => "sendText",
            Self::OpenLink => "openLink",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.raw() == raw)
    }
}

/// One action as the form shows it.
#[derive(Clone, Debug, Default)]
pub struct DraftAction {
    /// None for an action the form has no fields for; `raw` is written back.
    pub kind: Option<ActionKind>,
    /// The notification body, command, text to type, or link text.
    pub text: String,
    /// `notify` only.
    pub title: String,
    pub raw: Option<Value>,
}

impl DraftAction {
    pub fn new(kind: ActionKind) -> Self {
        Self { kind: Some(kind), ..Self::default() }
    }

    pub fn from_json(json: &Value) -> Self {
        let mut action = Self { raw: Some(json.clone()), ..Self::default() };
        let entry = json.as_object().filter(|dict| dict.len() == 1).and_then(|dict| dict.iter().next());
        let Some((key, value)) = entry else { return action };
        let Some(kind) = ActionKind::from_raw(key) else { return action };
        match kind {
            ActionKind::Notify => {
                if let Some(body) = value.as_str() {
                    action.text = body.to_string();
                } else if let Some(fields) = value.as_object().filter(|f| f.keys().all(|k| k == "title" || k == "body"))
                {
                    action.title = fields.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
                    action.text = fields.get("body").and_then(Value::as_str).unwrap_or_default().to_string();
                } else {
                    return action;
                }
            }
            ActionKind::MarkTab => {}
            ActionKind::Run | ActionKind::SendText | ActionKind::OpenLink => {
                let Some(text) = value.as_str() else { return action };
                action.text = text.to_string();
            }
        }
        action.kind = Some(kind);
        action
    }

    pub fn json(&self) -> Value {
        let single = |key: &str, value: Value| {
            let mut map = Map::new();
            map.insert(key.to_string(), value);
            Value::Object(map)
        };
        let Some(kind) = self.kind else {
            return self.raw.clone().unwrap_or_else(|| Value::Object(Map::new()));
        };
        match kind {
            ActionKind::Notify => {
                if self.title.is_empty() {
                    return if self.text.is_empty() {
                        single("notify", Value::Object(Map::new()))
                    } else {
                        single("notify", Value::from(self.text.clone()))
                    };
                }
                let mut fields = Map::new();
                fields.insert("title".into(), Value::from(self.title.clone()));
                if !self.text.is_empty() {
                    fields.insert("body".into(), Value::from(self.text.clone()));
                }
                single("notify", Value::Object(fields))
            }
            ActionKind::MarkTab => single("markTab", Value::Object(Map::new())),
            ActionKind::Run | ActionKind::SendText | ActionKind::OpenLink => {
                single(kind.raw(), Value::from(self.text.clone()))
            }
        }
    }
}

impl PartialEq for DraftAction {
    fn eq(&self, other: &Self) -> bool {
        if self.kind != other.kind {
            return false;
        }
        if self.kind.is_none() {
            return self.json() == other.json();
        }
        self.text == other.text && self.title == other.title
    }
}

/// One rule as the form shows it. Built from a rule's JSON object and applied
/// back onto it, so everything the form has no field for stays as written.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleDraft {
    pub id: String,
    pub enabled: bool,
    /// The `when` values by key; an empty string means "not set".
    pub conditions: HashMap<String, String>,
    pub kind: DraftKind,
    pub profile: String,
    pub actions: Vec<DraftAction>,
    /// Seconds, as typed; empty uses the default.
    pub cooldown: String,
    pub alt_screen: bool,
}

impl Default for RuleDraft {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            conditions: HashMap::new(),
            kind: DraftKind::Profile,
            profile: String::new(),
            actions: Vec::new(),
            cooldown: String::new(),
            alt_screen: false,
        }
    }
}

impl RuleDraft {
    pub fn new(rule: &Map<String, Value>) -> Self {
        let mut draft = Self {
            id: rule.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
            enabled: rule.get("enabled").and_then(json::swift_bool).unwrap_or(true),
            ..Self::default()
        };
        if let Some(when) = rule.get("when").and_then(Value::as_object) {
            for key in RuleCondition::ORDERED_KEYS {
                if let Some(value) = when.get(key).and_then(Value::as_str) {
                    draft.conditions.insert(key.to_string(), value.to_string());
                }
            }
        }
        match rule.get("then") {
            Some(Value::Object(then)) if then.get("profile").is_some_and(Value::is_string) => {
                draft.kind = DraftKind::Profile;
                draft.profile = then["profile"].as_str().unwrap_or_default().to_string();
            }
            Some(Value::Array(list)) => {
                draft.kind = DraftKind::Actions;
                draft.actions = list.iter().map(DraftAction::from_json).collect();
            }
            Some(single @ Value::Object(_)) => {
                draft.kind = DraftKind::Actions;
                draft.actions = vec![DraftAction::from_json(single)];
            }
            _ => {}
        }
        draft.cooldown = match rule.get("cooldown") {
            Some(Value::Number(n)) => json::number_string(n),
            Some(Value::Bool(b)) => (if *b { "1" } else { "0" }).to_string(),
            _ => String::new(),
        };
        draft.alt_screen = rule.get("altScreen").and_then(json::swift_bool).unwrap_or(false);
        draft
    }

    pub fn has_output(&self) -> bool {
        self.conditions.get("output").is_some_and(|s| !s.is_empty())
    }

    /// What stops this draft from being written; None when it can be.
    pub fn problem(&self) -> Option<&'static str> {
        let seconds = self.cooldown.trim_matches([' ', '\t']);
        if !seconds.is_empty() && seconds.parse::<f64>().is_err() {
            return Some("Cooldown must be a number of seconds.");
        }
        if self.kind == DraftKind::Profile && self.profile.is_empty() {
            return Some("Choose a profile.");
        }
        None
    }

    /// `rule` with the form's fields written over it. Keys the form doesn't
    /// know stay, and a default is only written where the key was already there.
    pub fn applied(&self, rule: &Map<String, Value>) -> Map<String, Value> {
        let mut out = rule.clone();
        let name = self.id.trim_matches([' ', '\t']);
        if name.is_empty() {
            out.remove("id");
        } else {
            out.insert("id".into(), Value::from(name));
        }
        if !self.enabled || rule.contains_key("enabled") {
            out.insert("enabled".into(), Value::Bool(self.enabled));
        }

        let mut when = rule.get("when").and_then(Value::as_object).cloned().unwrap_or_default();
        for key in RuleCondition::ORDERED_KEYS {
            let value = self.conditions.get(key).map(|s| s.trim_matches([' ', '\t'])).unwrap_or_default();
            if value.is_empty() {
                when.remove(key);
            } else {
                when.insert(key.into(), Value::from(value));
            }
        }
        out.insert("when".into(), Value::Object(when));

        match self.kind {
            DraftKind::Profile => {
                let mut then = rule.get("then").and_then(Value::as_object).cloned().unwrap_or_default();
                if !then.contains_key("profile") {
                    then = Map::new();
                }
                then.insert("profile".into(), Value::from(self.profile.clone()));
                out.insert("then".into(), Value::Object(then));
            }
            DraftKind::Actions => {
                let mut list: Vec<Value> = self.actions.iter().map(DraftAction::json).collect();
                let was_single =
                    rule.get("then").and_then(Value::as_object).is_some_and(|then| !then.contains_key("profile"));
                let then = if was_single && list.len() == 1 { list.remove(0) } else { Value::Array(list) };
                out.insert("then".into(), then);
            }
        }

        match self.cooldown.trim_matches([' ', '\t']).parse::<f64>() {
            Ok(value) if value == value.round() && value.abs() < 1e9 => {
                out.insert("cooldown".into(), Value::from(value as i64));
            }
            Ok(value) => {
                out.insert("cooldown".into(), json::num(value));
            }
            Err(_) => {
                out.remove("cooldown");
            }
        }
        if self.alt_screen || rule.contains_key("altScreen") {
            out.insert("altScreen".into(), Value::Bool(self.alt_screen));
        }
        out
    }

    /// Why the parser would skip this rule; None when it loads.
    pub fn parse_problem(rule: &Map<String, Value>) -> Option<String> {
        let list = Value::Array(vec![Value::Object(rule.clone())]);
        match RuleSet::parse_value(&list) {
            Ok((set, problems)) if set.rules.is_empty() => {
                Some(problems.into_iter().next().unwrap_or_else(|| "The rule is not valid.".into()))
            }
            Ok(_) => None,
            Err(_) => Some("The rule can't be written as JSON.".into()),
        }
    }

    /// One line for the rule list, for example `host *.prod → profile Production`.
    pub fn summary(rule: &Map<String, Value>) -> String {
        let draft = Self::new(rule);
        let when: Vec<String> = RuleCondition::ORDERED_KEYS
            .iter()
            .filter_map(|key| draft.conditions.get(*key).map(|value| format!("{key} {value}")))
            .collect();
        let then = match draft.kind {
            DraftKind::Profile if draft.profile.is_empty() => "nothing".to_string(),
            DraftKind::Profile => format!("profile {}", draft.profile),
            DraftKind::Actions => draft
                .actions
                .iter()
                .map(|action| action.kind.map_or("custom action", ActionKind::raw))
                .collect::<Vec<_>>()
                .join(", "),
        };
        let when = if when.is_empty() { "no condition".to_string() } else { when.join(", ") };
        format!("{when} → {then}")
    }
}

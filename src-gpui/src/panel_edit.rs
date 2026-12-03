use super::{Table, Workbench};
use gpui::{AppContext, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldTarget {
    Row(Table, usize, &'static str),
    Body(&'static str),
    Auth(&'static str, &'static str),
    AuthType,
    Script(&'static str),
    NodeAuth(&'static str, &'static str),
    NodeAuthType,
    NodeScript(&'static str),
    NodeVariable(usize, &'static str),
}

impl FieldTarget {
    fn is_multiline(self) -> bool {
        self == Self::Body("raw") || matches!(self, Self::Script(_) | Self::NodeScript(_))
    }

    pub(super) fn is_node(self) -> bool {
        matches!(
            self,
            Self::NodeAuth(..) | Self::NodeAuthType | Self::NodeScript(_) | Self::NodeVariable(..)
        )
    }

    fn value(self, owner: &Value) -> &Value {
        match self {
            Self::Row(table, index, key) => &table.rows(owner)[index][key],
            Self::Body(key) => &owner["body"][key],
            Self::Auth(kind, key) | Self::NodeAuth(kind, key) => &owner["auth"][kind][key],
            Self::AuthType | Self::NodeAuthType => &owner["auth"]["type"],
            Self::Script(key) | Self::NodeScript(key) => &owner["scripts"][key],
            Self::NodeVariable(index, key) => &owner["variables"][index][key],
        }
    }

    fn replace(self, owner: &mut Value, value: Value) -> bool {
        if let Self::NodeVariable(index, key) = self {
            let Some(rows) = property(owner, "variables").and_then(|rows| rows.as_array_mut())
            else {
                return false;
            };
            let Some(row) = rows.get_mut(index) else {
                return false;
            };
            let Some(field) = property(row, key) else {
                return false;
            };
            if *field == value {
                return false;
            }
            *field = value;
            return true;
        }
        let (object, key) = match self {
            Self::Row(table, index, key) => {
                let Some(row) = table.rows_mut(owner).and_then(|rows| rows.get_mut(index)) else {
                    return false;
                };
                (row, key)
            }
            Self::Body(key) => {
                let Some(body) = property(owner, "body") else {
                    return false;
                };
                (body, key)
            }
            Self::Auth(kind, key) | Self::NodeAuth(kind, key) => {
                let Some(auth) = property(owner, "auth").and_then(|auth| property(auth, kind))
                else {
                    return false;
                };
                (auth, key)
            }
            Self::AuthType | Self::NodeAuthType => {
                let Some(auth) = property(owner, "auth") else {
                    return false;
                };
                (auth, "type")
            }
            Self::Script(key) | Self::NodeScript(key) => {
                let Some(script) = property(owner, "scripts") else {
                    return false;
                };
                (script, key)
            }
            Self::NodeVariable(..) => unreachable!(),
        };
        let Some(field) = property(object, key) else {
            return false;
        };
        if *field == value {
            return false;
        }
        *field = value;
        true
    }
}

pub(crate) struct FieldEditor {
    target: FieldTarget,
    input: Entity<InputState>,
    subscription: Subscription,
}

impl Workbench {
    pub(super) fn field_input(&self, target: FieldTarget) -> Option<&Entity<InputState>> {
        let editor = self.panel_editor.as_ref()?;
        (editor.target == target).then_some(&editor.input)
    }

    pub(super) fn edit_field(
        &mut self,
        target: FieldTarget,
        masked: bool,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = if target.is_node() {
            let Some(node) = self.settings_node() else {
                return;
            };
            target.value(node).as_str().unwrap_or("").to_owned()
        } else {
            let Some(request) = self.active_request() else {
                return;
            };
            target.value(request).as_str().unwrap_or("").to_owned()
        };
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(target.is_multiline())
                .placeholder(placeholder)
                .masked(masked)
        });
        state.update(cx, |input, cx| input.set_value(value, window, cx));
        let subscription = cx.subscribe_in(&state, window, move |this, input, event, _, cx| {
            if this
                .panel_editor
                .as_ref()
                .is_none_or(|editor| editor.input.entity_id() != input.entity_id())
            {
                return;
            }
            match event {
                InputEvent::Change => {
                    let value = Value::String(input.read(cx).value().to_string());
                    this.set_request_field(target, value, cx);
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } if !target.is_multiline() => {
                    if let Some(editor) = this.panel_editor.take() {
                        drop(editor.subscription);
                    }
                    cx.notify();
                }
                InputEvent::Blur => {
                    if let Some(editor) = this.panel_editor.take() {
                        drop(editor.subscription);
                    }
                    cx.notify();
                }
                _ => {}
            }
        });
        self.panel_editor = Some(FieldEditor {
            target,
            input: state.clone(),
            subscription,
        });
        state.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn set_request_field(
        &mut self,
        target: FieldTarget,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let oauth_owner = if target.is_node() {
            matches!(
                target,
                FieldTarget::NodeAuthType | FieldTarget::NodeAuth("oauth2", _)
            )
            .then(|| self.settings_node())
            .flatten()
            .filter(|node| node["auth"]["type"] == "oauth2")
            .and_then(|node| node["id"].as_str())
            .map(|id| crate::prepare::scoped_owner(&self.workspace().id, id))
        } else {
            matches!(
                target,
                FieldTarget::AuthType | FieldTarget::Auth("oauth2", _)
            )
            .then(|| self.active_request())
            .flatten()
            .filter(|request| request["auth"]["type"] == "oauth2")
            .and_then(|request| request["id"].as_str())
            .map(|id| crate::prepare::scoped_owner(&self.workspace().id, id))
        };
        let replaced = if target.is_node() {
            self.settings_node_mut()
                .is_some_and(|node| target.replace(node, value))
        } else {
            self.active_request_mut()
                .is_some_and(|request| target.replace(request, value))
        };
        if replaced {
            if let Some(owner) = oauth_owner {
                self.session.oauth.invalidate(&owner);
            }
            self.changed(cx);
        }
    }

    pub(super) fn add_request_row(
        &mut self,
        table: Table,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rows) = self
            .active_request_mut()
            .and_then(|request| table.rows_mut(request))
        else {
            return;
        };
        let index = rows.len();
        rows.push(json!({"key": "", "value": "", "enabled": true}));
        self.changed(cx);
        self.edit_field(
            FieldTarget::Row(table, index, "key"),
            false,
            "Key",
            window,
            cx,
        );
    }

    pub(super) fn add_node_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.settings_node_mut() else {
            return;
        };
        if !node["variables"].is_array() {
            node["variables"] = json!([]);
        }
        let Some(rows) = node["variables"].as_array_mut() else {
            return;
        };
        let index = rows.len();
        rows.push(json!({"key":"","value":"","enabled":true,"secret":false}));
        self.changed(cx);
        self.edit_field(
            FieldTarget::NodeVariable(index, "key"),
            false,
            "Variable key",
            window,
            cx,
        );
    }

    pub(super) fn remove_request_row(
        &mut self,
        table: Table,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(rows) = self
            .active_request_mut()
            .and_then(|request| table.rows_mut(request))
        else {
            return;
        };
        if index < rows.len() {
            rows.remove(index);
            self.panel_editor = None;
            self.changed(cx);
        }
    }
}

impl Table {
    pub(super) fn rows(self, request: &Value) -> &Value {
        match self {
            Self::Query => &request["params"],
            Self::Headers => &request["headers"],
            Self::Multipart | Self::UrlEncoded => &request["body"]["form"],
            Self::Path => &request["pathVars"],
        }
    }

    fn rows_mut(self, request: &mut Value) -> Option<&mut Vec<Value>> {
        let slot = match self {
            Self::Query => property(request, "params"),
            Self::Headers => property(request, "headers"),
            Self::Multipart | Self::UrlEncoded => property(property(request, "body")?, "form"),
            Self::Path => property(request, "pathVars"),
        }?;
        if slot.is_null() {
            *slot = Value::Array(Vec::new());
        }
        slot.as_array_mut()
    }
}

fn property<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    if value.is_null() {
        *value = Value::Object(Map::new());
    }
    Some(value.as_object_mut()?.entry(key).or_insert(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_the_requested_section_without_dropping_unknown_data() {
        let mut request = json!({
            "body": {"mode": "raw", "raw": "old", "extra": [1, 2]},
            "headers": [{"key": "X-Trace", "value": "old", "enabled": false, "extra": "keep"}],
        });
        assert!(FieldTarget::Body("raw").replace(&mut request, json!("{\n  \"key\": true\n}")));
        assert!(FieldTarget::Row(Table::Headers, 0, "value").replace(&mut request, json!("new")));
        assert_eq!(request["headers"][0]["value"], "new");
        assert_eq!(request["headers"][0]["enabled"], false);
        assert_eq!(request["headers"][0]["extra"], "keep");
        assert_eq!(request["body"]["extra"], json!([1, 2]));
        assert_eq!(request["body"]["raw"], "{\n  \"key\": true\n}");
    }

    #[test]
    fn form_fields_cannot_overwrite_query_parameters() {
        let mut request = json!({"params": [{"key": "query", "value": "1"}]});
        Table::UrlEncoded
            .rows_mut(&mut request)
            .unwrap()
            .push(json!({"key": "form", "value": "field"}));
        assert!(
            FieldTarget::Row(Table::UrlEncoded, 0, "value").replace(&mut request, json!("updated"))
        );
        assert_eq!(request["body"]["form"][0]["value"], "updated");
        assert_eq!(request["params"][0]["value"], "1");
        assert!(
            !FieldTarget::Row(Table::Headers, 42, "value").replace(&mut request, json!("never"))
        );
    }

    #[test]
    fn malformed_body_is_not_overwritten_by_an_edit() {
        let mut request = json!({"body": "legacy data"});
        assert!(!FieldTarget::Body("raw").replace(&mut request, json!("new")));
        assert_eq!(request["body"], "legacy data");
    }

    #[test]
    fn node_fields_edit_the_collection_instead_of_a_request_tab() {
        let mut node = json!({
            "id": "collection-1",
            "auth": {"type": "noauth", "bearer": {"token": "old"}},
            "scripts": {"pre": "old pre", "test": "old test"},
            "variables": [{"key": "base", "value": "https://old"}],
        });
        assert!(FieldTarget::NodeAuthType.replace(&mut node, json!("bearer")));
        assert!(FieldTarget::NodeAuth("bearer", "token").replace(&mut node, json!("secret")));
        assert!(FieldTarget::NodeScript("pre").replace(&mut node, json!("new pre")));
        assert!(FieldTarget::NodeVariable(0, "value").replace(&mut node, json!("https://new")));
        assert_eq!(node["auth"]["type"], "bearer");
        assert_eq!(node["auth"]["bearer"]["token"], "secret");
        assert_eq!(node["scripts"]["pre"], "new pre");
        assert_eq!(node["scripts"]["test"], "old test");
        assert_eq!(node["variables"][0]["value"], "https://new");
        assert_eq!(node["variables"][0]["key"], "base");
        assert!(!FieldTarget::NodeVariable(4, "value").replace(&mut node, json!("never")));
    }
}

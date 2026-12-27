use super::AntigravityDialect;
use crate::acp::QuestionForms;
use agent_client_protocol_schema::v1::{
    ElicitationAcceptAction, ElicitationAction, ElicitationContentValue as Content,
    ElicitationPropertySchema as Property, ElicitationSchema, MultiSelectItems, StringPropertySchema,
};
use crowbar_protocol::lever::{RequestQuestion, RequestQuestionOption};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

impl QuestionForms for AntigravityDialect {
    fn is_question_tool(&self, update: &Value, known: bool) -> bool {
        update.get("name").map_or(known, |name| name == "ask_question")
            && update.get("kind").map_or(known, |kind| kind == "other")
    }

    fn questions(&self, schema: &ElicitationSchema) -> Option<Vec<RequestQuestion>> {
        if schema.properties.is_empty()
            || schema.required.is_some()
            || schema.meta.is_some()
            || schema.title.is_some()
            || schema.description.is_some()
        {
            return None;
        }
        let mut ordered = BTreeMap::new();
        for (id, field) in &schema.properties {
            if id.ends_with("_other") {
                continue;
            }
            let number = id.strip_prefix('q')?.parse::<u32>().ok()?;
            if number == 0 || id != &format!("q{number}") {
                return None;
            }
            let Property::String(other) = schema.properties.get(&format!("{id}_other"))? else {
                return None;
            };
            if other.title.as_deref() != Some("Other") || other.one_of.is_some() || !plain_string(other) {
                return None;
            }
            ordered.insert(number, question(id, field)?);
        }
        (ordered.len() * 2 == schema.properties.len()).then(|| ordered.into_values().collect())
    }

    fn generic_message(&self, message: &str) -> bool {
        let message = message.trim();
        message == "The agent has a question."
            || message
                .strip_prefix("The agent has ")
                .and_then(|rest| rest.strip_suffix(" questions."))
                .is_some_and(|count| count.parse::<u32>().is_ok())
    }

    fn answer(&self, questions: &[RequestQuestion], responses: &BTreeMap<String, String>) -> ElicitationAction {
        let mut content = BTreeMap::new();
        for q in questions {
            let Some(text) = responses.get(&q.id).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                return ElicitationAction::Cancel;
            };
            let option = |part: &str| q.options.iter().find(|o| o.label == part).map(|o| o.id.clone());
            let value = if q.multi_select {
                text.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(option)
                    .collect::<Option<Vec<_>>>()
                    .filter(|choices| !choices.is_empty())
                    .map(Content::StringArray)
            } else {
                option(text).map(Content::String)
            };
            if let Some(choice) = value {
                content.insert(q.id.clone(), choice);
            } else {
                content.insert(format!("{}_other", q.id), Content::String(text.into()));
            }
        }
        ElicitationAction::Accept(ElicitationAcceptAction::new().content(content))
    }
}

fn plain_string(field: &StringPropertySchema) -> bool {
    field.min_length.is_none()
        && field.max_length.is_none()
        && field.pattern.is_none()
        && field.format.is_none()
        && field.default.is_none()
        && field.enum_values.is_none()
        && field.meta.is_none()
}

fn question(id: &str, field: &Property) -> Option<RequestQuestion> {
    let (title, choices, multi_select) = match field {
        Property::String(s) if plain_string(s) && s.description.is_none() => (&s.title, s.one_of.as_ref()?, false),
        Property::Array(a)
            if a.description.is_none()
                && a.default.is_none()
                && a.min_items.is_none()
                && a.max_items.is_none()
                && a.meta.is_none() =>
        {
            let MultiSelectItems::Titled(items) = &a.items else {
                return None;
            };
            if items.meta.is_some() {
                return None;
            }
            (&a.title, &items.options, true)
        }
        _ => return None,
    };
    let prompt = title.as_deref()?.trim();
    if prompt.is_empty() || choices.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut options = Vec::new();
    for item in choices {
        let label = item.title.trim();
        let key = item.value.as_str();
        if item.meta.is_some()
            || key.is_empty()
            || key.trim() != key
            || label.is_empty()
            || (multi_select && (key.contains(',') || label.contains(',')))
            || !seen.insert(key)
            || (label != key && !seen.insert(label))
        {
            return None;
        }
        options.push(RequestQuestionOption {
            id: item.value.clone(),
            label: label.into(),
            description: item.description.clone(),
            preview: None,
        });
    }
    Some(RequestQuestion {
        id: id.into(),
        prompt: prompt.into(),
        header: None,
        options,
        multi_select,
        answer: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn schema() -> Value {
        json!({"type":"object","properties":{
            "q10":{"type":"string","title":"Which one?","oneOf":[
                {"const":"start","title":"First","description":"At the beginning"},
                {"const":"end","title":"Last"}
            ]},
            "q10_other":{"type":"string","title":"Other"},
            "q2":{"type":"array","title":"Which colors?","items":{"anyOf":[
                {"const":"r","title":"Red"},{"const":"b","title":"Blue"}
            ]}},
            "q2_other":{"type":"string","title":"Other"}
        }})
    }

    #[test]
    fn a_form_orders_numbered_questions_and_returns_the_original_option_values() {
        let dialect = AntigravityDialect::default();
        let questions = dialect.questions(&serde_json::from_value(schema()).unwrap()).unwrap();
        assert_eq!(questions[0].id, "q2");
        assert_eq!(questions[1].id, "q10");
        assert_eq!(questions[1].options[0].description.as_deref(), Some("At the beginning"));
        let responses = BTreeMap::from([("q10".into(), "First".into()), ("q2".into(), "Blue, Red".into())]);
        let action = dialect.answer(&questions, &responses);
        assert_eq!(
            serde_json::to_value(action).unwrap(),
            json!({"action":"accept","content":{"q2":["b","r"],"q10":"start"}})
        );
    }

    #[test]
    fn only_the_message_every_form_carries_is_generic() {
        let dialect = AntigravityDialect::default();
        for message in [
            "The agent has a question.",
            " The agent has a question.\n",
            "The agent has 2 questions.",
            "The agent has 12 questions.",
        ] {
            assert!(dialect.generic_message(message), "{message:?}");
        }
        for message in [
            "",
            "Question",
            "The agent has a question about the release branch.",
            "The agent has many questions.",
            "The agent has 2 questions. Answer before Friday.",
            "Which branch ships?",
        ] {
            assert!(!dialect.generic_message(message), "{message:?}");
        }
    }

    #[test]
    fn unmatched_fields_constraints_and_ambiguous_choices_cancel_the_whole_form() {
        let dialect = AntigravityDialect::default();
        for (field, value) in [
            ("/properties/q10/oneOf/1/title", json!("First")),
            ("/properties/q10/oneOf/1/const", json!("start")),
            ("/properties/q10/oneOf/1/title", json!("start")),
            ("/properties/q10/title", json!(" ")),
            ("/properties/q2/items/anyOf/0/title", json!("Red, Blue")),
            (
                "/properties/q2_other",
                json!({"type":"string","title":"Other","format":"email"}),
            ),
            ("/properties/q2_other", json!({"type":"integer"})),
            ("/properties/q2/items/anyOf", json!([])),
        ] {
            let mut input = schema();
            *input.pointer_mut(field).unwrap() = value;
            assert!(
                dialect.questions(&serde_json::from_value(input).unwrap()).is_none(),
                "{field}"
            );
        }
        for key in ["q10_other", "q2"] {
            let mut input = schema();
            input["properties"].as_object_mut().unwrap().remove(key);
            assert!(dialect.questions(&serde_json::from_value(input).unwrap()).is_none());
        }
    }
}

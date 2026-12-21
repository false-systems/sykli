//! Shared checks for the vendored `sdlc.v1.vectors.json` contract.
//! This file is copied by `scripts/vendor-sdlc-contract.sh`; do not edit copies.

use serde_json::Value;
use std::collections::BTreeSet;

fn vectors() -> Result<Value, String> {
    serde_json::from_str(include_str!("sdlc.v1.vectors.json"))
        .map_err(|error| format!("invalid sdlc.v1 vectors: {error}"))
}

fn strings(value: &Value) -> Result<BTreeSet<String>, String> {
    value
        .as_array()
        .ok_or_else(|| "expected an array of strings".to_owned())?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "expected an array of strings".to_owned())
        })
        .collect()
}

fn payload(kind: &str) -> Result<Value, String> {
    let all = vectors()?;
    all["payloads"]
        .get(kind)
        .cloned()
        .ok_or_else(|| format!("no payload contract for {kind}"))
}

/// Check one producer payload against its required, optional, and forbidden
/// keys. Unknown keys are errors too: the contract is an allowlist.
pub fn check_payload(kind: &str, data: &Value) -> Result<(), String> {
    let contract = payload(kind)?;
    let object = data
        .as_object()
        .ok_or_else(|| format!("{kind}: payload is not an object"))?;
    let required = strings(&contract["required"])?;
    let optional = strings(&contract["optional"])?;
    let forbidden = strings(&contract["forbidden"])?;

    for key in object.keys() {
        if forbidden.contains(key) {
            return Err(format!("{kind}: forbidden private key `{key}`"));
        }
        if !required.contains(key) && !optional.contains(key) {
            return Err(format!("{kind}: undocumented key `{key}`"));
        }
    }
    for key in required {
        if !object.contains_key(&key) {
            return Err(format!("{kind}: missing required key `{key}`"));
        }
    }
    Ok(())
}

pub fn valid_payload(kind: &str) -> Result<Value, String> {
    Ok(payload(kind)?["valid"].clone())
}

pub fn invalid_payloads(kind: &str) -> Result<Vec<Value>, String> {
    Ok(payload(kind)?["invalid"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn check_chain_payloads(all: &Value) -> Result<(), String> {
    for case in all["chains"].as_array().into_iter().flatten() {
        for event in case["events"].as_array().into_iter().flatten() {
            let kind = event["type"]
                .as_str()
                .ok_or_else(|| "chain event type must be a string".to_owned())?;
            check_payload(kind, &event["data"])?;
        }
    }
    Ok(())
}

/// Return chain cases applicable to one tool, with the shared envelope
/// defaults expanded. Producers and readers run only their own role's cases.
pub fn chain_cases(tool: &str) -> Result<Vec<Value>, String> {
    let all = vectors()?;
    check_chain_payloads(&all)?;
    let defaults = all["chain_defaults"].clone();
    let mut selected = Vec::new();
    for case in all["chains"].as_array().cloned().unwrap_or_default() {
        let applies = case["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|candidate| candidate == tool));
        if !applies {
            continue;
        }
        let mut case = case;
        for event in case["events"].as_array_mut().into_iter().flatten() {
            if let Some(defaults) = defaults.as_object() {
                for (key, value) in defaults {
                    if event.get(key).is_none() {
                        event[key] = value.clone();
                    }
                }
            }
            let kind = event["type"].as_str().unwrap_or_default();
            event["schema_id"] = Value::String(format!("sdlc.{kind}"));
        }
        selected.push(case);
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn payload_examples_accept_valid_and_reject_invalid_data() {
        let all = vectors().unwrap();
        for (kind, _) in all["payloads"].as_object().unwrap() {
            check_payload(kind, &valid_payload(kind).unwrap()).unwrap();
            for invalid in invalid_payloads(kind).unwrap() {
                assert!(check_payload(kind, &invalid).is_err(), "{kind}: {invalid}");
            }
        }
    }

    #[test]
    fn private_and_undocumented_keys_are_refused() {
        assert!(check_payload(
            "work.started",
            &json!({"session":"100-42","program":"claude","repository":"/private/repo"})
        )
        .is_err());
        assert!(check_payload(
            "work.started",
            &json!({"session":"100-42","program":"claude","surprise":true})
        )
        .is_err());
    }

    #[test]
    fn chain_cases_are_filtered_by_reader_role() {
        assert!(!chain_cases("vessa").unwrap().is_empty());
        assert!(chain_cases("toimija").unwrap().is_empty());
    }

    #[test]
    fn chain_event_payloads_are_checked() {
        let mut private = vectors().unwrap();
        let events = private["chains"][0]["events"].as_array_mut().unwrap();
        let check = events
            .iter_mut()
            .find(|event| event["type"] == "check.finished")
            .unwrap();
        check["data"]["path"] = json!("/private/repo");
        assert!(check_chain_payloads(&private).is_err());

        let mut missing = vectors().unwrap();
        let events = missing["chains"][0]["events"].as_array_mut().unwrap();
        let trace = events
            .iter_mut()
            .find(|event| event["type"] == "session.traced")
            .unwrap();
        trace["data"].as_object_mut().unwrap().remove("commit");
        assert!(check_chain_payloads(&missing).is_err());
    }
}

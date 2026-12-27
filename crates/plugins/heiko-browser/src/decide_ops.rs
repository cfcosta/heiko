//! Decision-model-backed System-1 browser operations (`browser_find`,
//! `browser_act`, `browser_verify`).
//!
//! All questions, criteria, and calibrated routing thresholds live in this
//! module so they are easy to inspect and tune. These operations are only
//! exposed when the host has `heiko.decide` configured; otherwise `heiko-browser`
//! falls back cleanly to normal mode (`browser_snap` + `ref` / CSS actions).

use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow};
use heiko_decide::{Answer, Decider, PredicateCriteria, Question, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    backend::CdpClient,
    ops::{self, RefStore},
};

/// Probability threshold for taking an automatic high-confidence action or verdict.
pub const HIGH_THRESHOLD: f64 = 0.7;

/// Probability threshold below which a predicate is treated as a clear "no".
pub const LOW_THRESHOLD: f64 = 0.3;

/// Maximum candidate refs included in a single `Choice` question (below the
/// 255-option API cap for reliable calibration).
pub const MAX_CHOICE_CANDIDATES: usize = 240;

/// One ranked candidate returned when element matching is ambiguous.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateMatch {
    #[serde(rename = "ref")]
    pub ref_id: String,
    pub description: String,
    pub probability: f64,
}

/// Outcome of [`find_element`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FindOutcome {
    Matched {
        #[serde(rename = "ref")]
        ref_id: String,
        description: String,
        probability: f64,
        exists_probability: f64,
    },
    Ambiguous {
        exists_probability: f64,
        candidates: Vec<CandidateMatch>,
    },
    NotFound {
        exists_probability: f64,
        reason: String,
    },
}

/// Outcome of [`act_on_intent`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActOutcome {
    Acted {
        #[serde(rename = "ref")]
        ref_id: String,
        description: String,
        probability: f64,
        x: f64,
        y: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        typed: Option<usize>,
    },
    Ambiguous {
        exists_probability: f64,
        candidates: Vec<CandidateMatch>,
    },
    NotFound {
        exists_probability: f64,
        reason: String,
    },
}

/// Overall verification verdict from [`verify_goal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyStatus {
    Verified,
    Failed,
    Blocked,
    Uncertain,
}

/// Raw calibrated probabilities returned by [`verify_goal`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifyProbabilities {
    pub achieved: f64,
    pub has_error: f64,
    pub blocked: f64,
}

/// Outcome of [`verify_goal`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifyOutcome {
    pub status: VerifyStatus,
    pub probabilities: VerifyProbabilities,
    pub url: String,
    pub title: String,
}

/// Uses the configured [`Decider`] to locate the element ref matching `intent`
/// in one batched request (companion `Predicate` + `Choice` over indexed refs).
pub async fn find_element(
    client: &dyn CdpClient,
    decider: &dyn Decider,
    refs: &RefStore,
    target: Option<&str>,
    intent: &str,
) -> Result<FindOutcome> {
    let (info, snapshot) =
        ops::snap_indexed(client, target, Some(refs)).await?;
    if snapshot.refs.is_empty() {
        return Ok(FindOutcome::NotFound {
            exists_probability: 0.0,
            reason: "no addressable elements found in accessibility tree"
                .to_owned(),
        });
    }

    let candidates: Vec<_> =
        snapshot.refs.iter().take(MAX_CHOICE_CANDIDATES).collect();

    let elements_json: Vec<Value> = candidates
        .iter()
        .map(|r| {
            json!({
                "ref": r.id,
                "description": r.describe(),
            })
        })
        .collect();

    let state = json!({
        "intent": intent,
        "page_url": info.url,
        "page_title": info.title,
        "elements": elements_json,
    });

    let mut choice_criteria: BTreeMap<String, Value> = BTreeMap::new();
    let mut descriptions: BTreeMap<String, String> = BTreeMap::new();
    for r in &candidates {
        let desc = r.describe();
        choice_criteria.insert(r.id.clone(), Value::String(desc.clone()));
        descriptions.insert(r.id.clone(), desc);
    }

    let exists_q = Question::Predicate {
        instructions: Value::String(
            "Does `elements` contain an element that matches `intent`?"
                .to_owned(),
        ),
        criteria: Some(PredicateCriteria {
            yes: Some(Value::String(
                "One of the listed elements clearly corresponds to `intent`."
                    .to_owned(),
            )),
            no: Some(Value::String(
                "None of the listed elements matches `intent`.".to_owned(),
            )),
        }),
    };

    let choice_q = Question::Choice {
        instructions: Value::String(
            "Which element in `elements` best matches `intent`?".to_owned(),
        ),
        criteria: choice_criteria,
    };

    let request = Request::new(state)
        .question("exists", exists_q)
        .question("element", choice_q);

    let response = decider
        .ask(&request)
        .await
        .context("decider request failed during browser_find")?;

    let exists_prob = match response.answers.get("exists") {
        Some(Answer::Predicate { predicate }) => *predicate,
        other => {
            return Err(anyhow!(
                "unexpected decider answer for `exists`: {other:?}"
            ));
        }
    };

    let (chosen, probs) = match response.answers.get("element") {
        Some(Answer::Choice {
            choice,
            probabilities,
            ..
        }) => (choice.clone(), probabilities.clone()),
        other => {
            return Err(anyhow!(
                "unexpected decider answer for `element`: {other:?}"
            ));
        }
    };

    if exists_prob < LOW_THRESHOLD {
        return Ok(FindOutcome::NotFound {
            exists_probability: exists_prob,
            reason: format!(
                "no element matched `{intent}` (exists={exists_prob:.2})"
            ),
        });
    }

    let top_prob = probs.get(&chosen).copied().unwrap_or(0.0);
    if exists_prob >= HIGH_THRESHOLD && top_prob >= HIGH_THRESHOLD {
        let description = descriptions
            .get(&chosen)
            .cloned()
            .unwrap_or_else(|| chosen.clone());
        return Ok(FindOutcome::Matched {
            ref_id: chosen,
            description,
            probability: top_prob,
            exists_probability: exists_prob,
        });
    }

    let mut ranked: Vec<CandidateMatch> = probs
        .into_iter()
        .map(|(ref_id, probability)| {
            let description = descriptions
                .get(&ref_id)
                .cloned()
                .unwrap_or_else(|| ref_id.clone());
            CandidateMatch {
                ref_id,
                description,
                probability,
            }
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.probability
            .partial_cmp(&a.probability)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.ref_id.cmp(&b.ref_id))
    });
    ranked.truncate(3);

    Ok(FindOutcome::Ambiguous {
        exists_probability: exists_prob,
        candidates: ranked,
    })
}

/// Locates the element matching `intent` via [`find_element`] and, only on a
/// high-confidence match, clicks it (and types `text` when provided).
pub async fn act_on_intent(
    client: &dyn CdpClient,
    decider: &dyn Decider,
    refs: &RefStore,
    target: Option<&str>,
    intent: &str,
    text: Option<&str>,
) -> Result<ActOutcome> {
    match find_element(client, decider, refs, target, intent).await? {
        FindOutcome::Matched {
            ref_id,
            description,
            probability,
            ..
        } => {
            let (x, y) = ops::click_ref(client, target, &ref_id, refs).await?;
            let typed = if let Some(input) = text {
                ops::type_text(client, target, input).await?;
                Some(input.chars().count())
            } else {
                None
            };
            Ok(ActOutcome::Acted {
                ref_id,
                description,
                probability,
                x,
                y,
                typed,
            })
        }
        FindOutcome::Ambiguous {
            exists_probability,
            candidates,
        } => Ok(ActOutcome::Ambiguous {
            exists_probability,
            candidates,
        }),
        FindOutcome::NotFound {
            exists_probability,
            reason,
        } => Ok(ActOutcome::NotFound {
            exists_probability,
            reason,
        }),
    }
}

/// Verifies whether `goal` succeeded on the current page in one batched
/// decider request (3 atomic predicates: `achieved`, `has_error`, `blocked`).
pub async fn verify_goal(
    client: &dyn CdpClient,
    decider: &dyn Decider,
    refs: &RefStore,
    target: Option<&str>,
    goal: &str,
) -> Result<VerifyOutcome> {
    let (info, snapshot) =
        ops::snap_indexed(client, target, Some(refs)).await?;

    let state = json!({
        "goal": goal,
        "url": info.url,
        "title": info.title,
        "ax_tree": snapshot.tree,
    });

    let request = Request::new(state)
        .question(
            "achieved",
            Question::Predicate {
                instructions: Value::String(
                    "Does `ax_tree`, `url`, or `title` provide concrete \
                     evidence that `goal` succeeded?"
                        .to_owned(),
                ),
                criteria: Some(PredicateCriteria {
                    yes: Some(Value::String(
                        "Visible page state confirms `goal` was achieved."
                            .to_owned(),
                    )),
                    no: Some(Value::String(
                        "Page state does not confirm `goal` succeeded."
                            .to_owned(),
                    )),
                }),
            },
        )
        .question(
            "has_error",
            Question::Predicate {
                instructions: Value::String(
                    "Does `ax_tree` show a visible error message, validation \
                     failure, or failure alert?"
                        .to_owned(),
                ),
                criteria: None,
            },
        )
        .question(
            "blocked",
            Question::Predicate {
                instructions: Value::String(
                    "Is the page blocked by a login wall, cookie/consent \
                     modal, verification challenge, or permission gate?"
                        .to_owned(),
                ),
                criteria: None,
            },
        );

    let response = decider
        .ask(&request)
        .await
        .context("decider request failed during browser_verify")?;

    let achieved = extract_predicate(&response.answers, "achieved")?;
    let has_error = extract_predicate(&response.answers, "has_error")?;
    let blocked = extract_predicate(&response.answers, "blocked")?;

    // Ordered rules, safety/blockers first.
    let status = if blocked >= HIGH_THRESHOLD {
        VerifyStatus::Blocked
    } else if has_error >= HIGH_THRESHOLD {
        VerifyStatus::Failed
    } else if achieved >= HIGH_THRESHOLD {
        VerifyStatus::Verified
    } else if achieved < LOW_THRESHOLD {
        VerifyStatus::Failed
    } else {
        VerifyStatus::Uncertain
    };

    Ok(VerifyOutcome {
        status,
        probabilities: VerifyProbabilities {
            achieved,
            has_error,
            blocked,
        },
        url: info.url,
        title: info.title,
    })
}

fn extract_predicate(
    answers: &BTreeMap<String, Answer>,
    key: &str,
) -> Result<f64> {
    match answers.get(key) {
        Some(Answer::Predicate { predicate }) => Ok(*predicate),
        other => {
            Err(anyhow!("unexpected decider answer for `{key}`: {other:?}"))
        }
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use heiko_decide::{DecideUsage, Response, fake::FakeDecider};

    use super::*;
    use crate::backend::TargetInfo;

    fn fake_decider<const N: usize>(
        pairs: [(&'static str, Answer); N],
    ) -> FakeDecider {
        let answers: BTreeMap<String, Answer> =
            pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        FakeDecider::new(move |_req| {
            Ok(Response {
                model: "fake-decider".to_owned(),
                answers: answers.clone(),
                usage: DecideUsage::default(),
            })
        })
    }

    struct FakeAxClient {
        targets: Vec<TargetInfo>,
        ax_tree: Value,
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl FakeAxClient {
        fn new(ax_tree: Value) -> Self {
            Self {
                targets: vec![TargetInfo {
                    id: "TAB1".into(),
                    target_type: "page".into(),
                    title: "Checkout".into(),
                    url: "https://shop.example/checkout".into(),
                }],
                ax_tree,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl CdpClient for FakeAxClient {
        async fn send(
            &self,
            _session_id: Option<&str>,
            method: &str,
            params: Value,
        ) -> Result<Value> {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_owned(), params.clone()));
            match method {
                "Accessibility.enable"
                | "DOM.scrollIntoViewIfNeeded"
                | "Input.dispatchMouseEvent"
                | "Input.insertText" => Ok(json!({})),
                "Accessibility.getFullAXTree" => Ok(self.ax_tree.clone()),
                "DOM.getBoxModel" => Ok(json!({
                    "model": {
                        "content": [100.0, 200.0, 180.0, 200.0, 180.0, 240.0, 100.0, 240.0]
                    }
                })),
                _ => Ok(json!({})),
            }
        }

        async fn list_targets(&self) -> Result<Vec<TargetInfo>> {
            Ok(self.targets.clone())
        }

        async fn attach_target(&self, target_id: &str) -> Result<String> {
            Ok(format!("S-{target_id}"))
        }

        async fn close(&self) -> Result<()> {
            Ok(())
        }
    }

    fn sample_ax() -> Value {
        json!({
            "nodes": [
                {
                    "nodeId": "1",
                    "role": { "value": "RootWebArea" },
                    "name": { "value": "Checkout" },
                    "childIds": ["2", "3"]
                },
                {
                    "nodeId": "2",
                    "backendDOMNodeId": 42,
                    "role": { "value": "textbox" },
                    "name": { "value": "Email" },
                    "childIds": []
                },
                {
                    "nodeId": "3",
                    "backendDOMNodeId": 43,
                    "role": { "value": "button" },
                    "name": { "value": "Pay Now" },
                    "childIds": []
                }
            ]
        })
    }

    #[tokio::test]
    async fn find_element_routes_matched_ambiguous_and_not_found() {
        let client = FakeAxClient::new(sample_ax());
        let refs = RefStore::default();

        // High-confidence match
        let decider = fake_decider([
            ("exists", Answer::Predicate { predicate: 0.96 }),
            (
                "element",
                Answer::Choice {
                    choice: "e2".into(),
                    probabilities: BTreeMap::from([
                        ("e1".into(), 0.04),
                        ("e2".into(), 0.96),
                    ]),
                    confidence: 0.92,
                },
            ),
        ]);
        let found =
            find_element(&client, &decider, &refs, None, "submit payment")
                .await
                .unwrap();
        assert!(matches!(
            found,
            FindOutcome::Matched { ref ref_id, .. } if ref_id == "e2"
        ));

        // Ambiguous middle band
        let decider_amb = fake_decider([
            ("exists", Answer::Predicate { predicate: 0.65 }),
            (
                "element",
                Answer::Choice {
                    choice: "e2".into(),
                    probabilities: BTreeMap::from([
                        ("e1".into(), 0.45),
                        ("e2".into(), 0.55),
                    ]),
                    confidence: 0.10,
                },
            ),
        ]);
        let amb = find_element(&client, &decider_amb, &refs, None, "continue")
            .await
            .unwrap();
        assert!(matches!(
            amb,
            FindOutcome::Ambiguous { ref candidates, .. } if candidates.len() == 2
        ));

        // Clear not found
        let decider_none = fake_decider([
            ("exists", Answer::Predicate { predicate: 0.08 }),
            (
                "element",
                Answer::Choice {
                    choice: "e1".into(),
                    probabilities: BTreeMap::from([
                        ("e1".into(), 0.6),
                        ("e2".into(), 0.4),
                    ]),
                    confidence: 0.2,
                },
            ),
        ]);
        let missing =
            find_element(&client, &decider_none, &refs, None, "delete account")
                .await
                .unwrap();
        assert!(matches!(missing, FindOutcome::NotFound { .. }));
    }

    #[tokio::test]
    async fn act_on_intent_clicks_and_types_only_when_matched() {
        let client = FakeAxClient::new(sample_ax());
        let refs = RefStore::default();

        // Ambiguous -> must NOT click
        let decider_amb = fake_decider([
            ("exists", Answer::Predicate { predicate: 0.5 }),
            (
                "element",
                Answer::Choice {
                    choice: "e1".into(),
                    probabilities: BTreeMap::from([
                        ("e1".into(), 0.55),
                        ("e2".into(), 0.45),
                    ]),
                    confidence: 0.1,
                },
            ),
        ]);
        let out = act_on_intent(
            &client,
            &decider_amb,
            &refs,
            None,
            "email field",
            Some("a@b.com"),
        )
        .await
        .unwrap();
        assert!(matches!(out, ActOutcome::Ambiguous { .. }));
        assert!(
            !client
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(m, _)| m == "Input.dispatchMouseEvent")
        );

        // Matched -> clicks center (140, 220) and inserts text
        let decider_ok = fake_decider([
            ("exists", Answer::Predicate { predicate: 0.98 }),
            (
                "element",
                Answer::Choice {
                    choice: "e1".into(),
                    probabilities: BTreeMap::from([
                        ("e1".into(), 0.97),
                        ("e2".into(), 0.03),
                    ]),
                    confidence: 0.94,
                },
            ),
        ]);
        let out = act_on_intent(
            &client,
            &decider_ok,
            &refs,
            None,
            "email field",
            Some("a@b.com"),
        )
        .await
        .unwrap();
        match out {
            ActOutcome::Acted {
                ref_id,
                x,
                y,
                typed,
                ..
            } => {
                assert_eq!(ref_id, "e1");
                assert!((x - 140.0).abs() < 0.01);
                assert!((y - 220.0).abs() < 0.01);
                assert_eq!(typed, Some(7));
            }
            other => panic!("expected Acted, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn verify_goal_prioritizes_blocked_then_error_then_achieved() {
        let client = FakeAxClient::new(sample_ax());
        let refs = RefStore::default();

        // Blocked wins even if achieved is high
        let decider_blocked = fake_decider([
            ("achieved", Answer::Predicate { predicate: 0.8 }),
            ("has_error", Answer::Predicate { predicate: 0.1 }),
            ("blocked", Answer::Predicate { predicate: 0.92 }),
        ]);
        let v = verify_goal(&client, &decider_blocked, &refs, None, "checkout")
            .await
            .unwrap();
        assert_eq!(v.status, VerifyStatus::Blocked);

        // Error wins over achieved
        let decider_err = fake_decider([
            ("achieved", Answer::Predicate { predicate: 0.8 }),
            ("has_error", Answer::Predicate { predicate: 0.85 }),
            ("blocked", Answer::Predicate { predicate: 0.05 }),
        ]);
        let v = verify_goal(&client, &decider_err, &refs, None, "checkout")
            .await
            .unwrap();
        assert_eq!(v.status, VerifyStatus::Failed);

        // Clean verified
        let decider_ok = fake_decider([
            ("achieved", Answer::Predicate { predicate: 0.93 }),
            ("has_error", Answer::Predicate { predicate: 0.04 }),
            ("blocked", Answer::Predicate { predicate: 0.02 }),
        ]);
        let v = verify_goal(&client, &decider_ok, &refs, None, "checkout")
            .await
            .unwrap();
        assert_eq!(v.status, VerifyStatus::Verified);

        // Middle band -> uncertain
        let decider_mid = fake_decider([
            ("achieved", Answer::Predicate { predicate: 0.52 }),
            ("has_error", Answer::Predicate { predicate: 0.10 }),
            ("blocked", Answer::Predicate { predicate: 0.05 }),
        ]);
        let v = verify_goal(&client, &decider_mid, &refs, None, "checkout")
            .await
            .unwrap();
        assert_eq!(v.status, VerifyStatus::Uncertain);
    }
}

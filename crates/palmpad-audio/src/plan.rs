//! Serializable audio routing graph data model.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanNode {
    pub id: String,
    pub label: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEdge {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanBus {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanChain {
    pub bus: String,
    pub stages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioPlan {
    pub nodes: Vec<PlanNode>,
    pub edges: Vec<PlanEdge>,
    pub buses: Vec<PlanBus>,
    pub chains: Vec<PlanChain>,
}

impl Default for AudioPlan {
    fn default() -> Self {
        Self {
            nodes: vec![
                PlanNode {
                    id: "phone_mic".into(),
                    label: "手机麦克风".into(),
                    kind: "input".into(),
                },
                PlanNode {
                    id: "virtual_mic_bus".into(),
                    label: "虚拟麦克风总线".into(),
                    kind: "bus".into(),
                },
            ],
            edges: vec![PlanEdge {
                from: "phone_mic".into(),
                to: "virtual_mic_bus".into(),
            }],
            buses: vec![PlanBus {
                id: "virtual_mic_bus".into(),
                label: "虚拟麦克风总线".into(),
            }],
            chains: vec![PlanChain {
                bus: "virtual_mic_bus".into(),
                stages: vec![
                    "polarity".into(),
                    "hpf".into(),
                    "gate".into(),
                    "expander".into(),
                    "denoise".into(),
                    "eq3".into(),
                    "eq31".into(),
                    "comp".into(),
                    "upward".into(),
                    "agc".into(),
                    "limiter".into(),
                ],
            }],
        }
    }
}

impl AudioPlan {
    /// Remove duplicate edges and resolve to a deduplicated adjacency map.
    pub fn adjacency(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for node in &self.nodes {
            adj.entry(node.id.clone()).or_default();
        }
        for edge in &self.edges {
            adj.entry(edge.from.clone())
                .or_default()
                .insert(edge.to.clone());
            adj.entry(edge.to.clone()).or_default();
        }
        adj
    }
}

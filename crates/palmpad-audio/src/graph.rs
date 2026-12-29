//! DAG validation, cycle detection, topological order and weak components.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::plan::AudioPlan;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    Cycle(Vec<String>),
    UnknownNode(String),
}

/// Validate that every edge refers to a known node and that the graph is acyclic.
pub fn validate_dag(plan: &AudioPlan) -> Result<(), GraphError> {
    let nodes: BTreeSet<&str> = plan.nodes.iter().map(|n| n.id.as_str()).collect();
    for edge in &plan.edges {
        if !nodes.contains(edge.from.as_str()) {
            return Err(GraphError::UnknownNode(edge.from.clone()));
        }
        if !nodes.contains(edge.to.as_str()) {
            return Err(GraphError::UnknownNode(edge.to.clone()));
        }
    }
    topological_sort(plan).map(|_| ()).map_err(|e| match e {
        GraphError::Cycle(path) => GraphError::Cycle(path),
        GraphError::UnknownNode(id) => GraphError::UnknownNode(id),
    })
}

/// Kahn's algorithm with deterministic (lexicographic) ordering.
pub fn topological_sort(plan: &AudioPlan) -> Result<Vec<String>, GraphError> {
    let adj = plan.adjacency();
    let mut indegree: BTreeMap<String, usize> = adj.keys().map(|k| (k.clone(), 0)).collect();
    for edge in plan
        .edges
        .iter()
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect::<std::collections::BTreeSet<_>>()
    {
        if let Some(deg) = indegree.get_mut(edge.1) {
            *deg += 1;
        } else {
            return Err(GraphError::UnknownNode(edge.1.to_string()));
        }
    }
    if let Some(id) = plan
        .edges
        .iter()
        .find(|e| !indegree.contains_key(e.from.as_str()))
    {
        return Err(GraphError::UnknownNode(id.from.clone()));
    }

    let mut ready: VecDeque<String> = indegree
        .iter()
        .filter(|(_, &d)| d == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut order = Vec::with_capacity(adj.len());
    while let Some(id) = ready.pop_front() {
        order.push(id.clone());
        if let Some(next) = adj.get(&id) {
            for to in next {
                if let Some(deg) = indegree.get_mut(to) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        ready.push_back(to.clone());
                    }
                }
            }
        }
    }
    if order.len() != adj.len() {
        let remaining: BTreeSet<String> = adj
            .keys()
            .filter(|k| !order.contains(k))
            .map(|s| (*s).clone())
            .collect();
        return Err(GraphError::Cycle(remaining.into_iter().collect()));
    }
    Ok(order)
}

/// Group nodes by weak connectivity (ignoring edge direction).
pub fn weak_components(plan: &AudioPlan) -> Vec<Vec<String>> {
    let mut parent: BTreeMap<String, String> = plan
        .adjacency()
        .keys()
        .map(|k| (k.clone(), k.clone()))
        .collect();

    fn find(parent: &mut BTreeMap<String, String>, x: &str) -> String {
        let p = parent.get(x).cloned().unwrap_or_else(|| x.to_string());
        if p == x {
            return x.to_string();
        }
        let root = find(parent, &p);
        parent.insert(x.to_string(), root.clone());
        root
    }

    for edge in &plan.edges {
        let a = find(&mut parent, &edge.from);
        let b = find(&mut parent, &edge.to);
        if a != b {
            parent.insert(a, b);
        }
    }
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let ids: Vec<String> = parent.keys().cloned().collect();
    for id in ids {
        groups.entry(find(&mut parent, &id)).or_default().push(id);
    }
    groups.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{PlanEdge, PlanNode};

    fn plan(nodes: &[&str], edges: &[(&str, &str)]) -> AudioPlan {
        AudioPlan {
            nodes: nodes
                .iter()
                .map(|&id| PlanNode {
                    id: id.into(),
                    label: id.into(),
                    kind: "bus".into(),
                })
                .collect(),
            edges: edges
                .iter()
                .map(|&(from, to)| PlanEdge {
                    from: from.into(),
                    to: to.into(),
                })
                .collect(),
            buses: vec![],
            chains: vec![],
        }
    }

    #[test]
    fn topology_and_dedup() {
        let p = plan(&["c", "a", "b"], &[("a", "b"), ("a", "b"), ("b", "c")]);
        assert_eq!(validate_dag(&p), Ok(()));
        assert_eq!(
            topological_sort(&p),
            Ok(vec!["a".into(), "b".into(), "c".into()])
        );
    }

    #[test]
    fn cycle_detection() {
        let p = plan(&["a", "b"], &[("a", "b"), ("b", "a")]);
        assert!(matches!(validate_dag(&p), Err(GraphError::Cycle(_))));
    }

    #[test]
    fn weak_components_are_grouped() {
        let p = plan(&["a", "b", "c", "d"], &[("a", "b"), ("c", "d")]);
        let mut comps = super::weak_components(&p);
        comps.sort();
        assert_eq!(comps, vec![vec!["a", "b"], vec!["c", "d"]]);
    }

    #[test]
    fn unknown_node() {
        let p = plan(&["a"], &[("a", "ghost")]);
        assert!(matches!(validate_dag(&p), Err(GraphError::UnknownNode(_))));
    }
}

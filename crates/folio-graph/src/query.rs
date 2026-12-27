//! Queries over the full snapshot with an optional attachment filter.
use crate::{GraphEdge, GraphEdgeKind, GraphNodeKind, GraphSnapshot};
use std::collections::{HashMap, HashSet, VecDeque};

pub struct QueryGraph<'a> {
    snapshot: &'a GraphSnapshot,
    include_attachments: bool,
    incident: Vec<Vec<usize>>,
    incoming: Vec<usize>,
    edge_count: usize,
}

pub struct Neighbors<'a> {
    pub inbound: Vec<&'a GraphEdge>,
    pub outbound: Vec<&'a GraphEdge>,
    pub two_hop: HashMap<usize, Vec<&'a str>>,
}

#[derive(Default)]
pub struct Overview<'a> {
    pub markdown_count: usize,
    pub canvas_count: usize,
    pub edge_count: usize,
    pub hubs: Vec<usize>,
    pub orphans: Vec<usize>,
    pub unresolved: Vec<(usize, Vec<&'a str>)>,
}

pub struct Step<'a> {
    pub from: usize,
    pub to: usize,
    pub edge: &'a GraphEdge,
}

#[derive(Debug)]
pub struct Excluded;

impl GraphSnapshot {
    pub fn query(&self, include_attachments: bool) -> QueryGraph<'_> {
        let mut graph = QueryGraph {
            snapshot: self,
            include_attachments,
            incident: vec![Vec::new(); self.nodes.len()],
            incoming: vec![0; self.nodes.len()],
            edge_count: 0,
        };
        // Preserve snapshot order for both incident links and shortest-path ties.
        for (i, edge) in self.edges.iter().enumerate() {
            if !include_attachments
                && (edge.kind == GraphEdgeKind::MarkdownImage
                    || !graph.includes(edge.source)
                    || !graph.includes(edge.target))
            {
                continue;
            }
            graph.incident[edge.source].push(i);
            graph.incident[edge.target].push(i);
            graph.incoming[edge.target] += 1;
            graph.edge_count += 1;
        }
        graph
    }
}

impl<'a> QueryGraph<'a> {
    fn includes(&self, i: usize) -> bool {
        self.include_attachments || self.snapshot.nodes[i].kind != GraphNodeKind::Attachment
    }

    pub fn degree(&self, i: usize) -> usize {
        self.incident[i].len()
    }

    pub fn in_degree(&self, i: usize) -> usize {
        self.incoming[i]
    }

    pub fn neighbors(&self, center: usize, depth: u8) -> Result<Neighbors<'a>, Excluded> {
        if !self.includes(center) {
            return Err(Excluded);
        }
        let mut inbound = Vec::new();
        let mut outbound = Vec::new();
        let mut direct = HashSet::new();
        for &i in &self.incident[center] {
            let edge = &self.snapshot.edges[i];
            if edge.target == center {
                inbound.push(edge);
                direct.insert(edge.source);
            } else {
                outbound.push(edge);
                direct.insert(edge.target);
            }
        }
        let mut two_hop = HashMap::<usize, Vec<&str>>::new();
        if depth >= 2 {
            for &via in &direct {
                for &i in &self.incident[via] {
                    let edge = &self.snapshot.edges[i];
                    let other = if edge.source == via {
                        edge.target
                    } else {
                        edge.source
                    };
                    if other != center && !direct.contains(&other) {
                        let paths = two_hop.entry(other).or_default();
                        let path = self.snapshot.nodes[via].rel_path.as_str();
                        // Each intermediate node is processed once, including parallel edges.
                        if paths.last() != Some(&path) {
                            paths.push(path);
                        }
                    }
                }
            }
        }
        Ok(Neighbors {
            inbound,
            outbound,
            two_hop,
        })
    }

    pub fn overview(&self) -> Overview<'a> {
        let mut result = Overview {
            edge_count: self.edge_count,
            ..Default::default()
        };
        for (i, node) in self.snapshot.nodes.iter().enumerate() {
            match node.kind {
                GraphNodeKind::Markdown => result.markdown_count += 1,
                GraphNodeKind::Canvas => result.canvas_count += 1,
                GraphNodeKind::Unresolved => {
                    let mut sources = Vec::new();
                    for &ei in &self.incident[i] {
                        let edge = &self.snapshot.edges[ei];
                        if edge.target == i {
                            let path = self.snapshot.nodes[edge.source].rel_path.as_str();
                            if sources.last() != Some(&path) {
                                sources.push(path);
                            }
                        }
                    }
                    result.unresolved.push((i, sources));
                    continue;
                }
                GraphNodeKind::Attachment if self.degree(i) == 0 => continue,
                GraphNodeKind::Attachment => {}
            }
            if self.degree(i) == 0 {
                result.orphans.push(i);
            } else {
                result.hubs.push(i);
            }
        }
        result
    }

    /// An empty path connects a node to itself. None means no route.
    pub fn path(
        &self,
        start: usize,
        goal: usize,
        directed: bool,
    ) -> Result<Option<Vec<Step<'a>>>, Excluded> {
        if !self.includes(start) || !self.includes(goal) {
            return Err(Excluded);
        }
        if start == goal {
            return Ok(Some(Vec::new()));
        }
        let mut prev = vec![None; self.snapshot.nodes.len()];
        let mut queue = VecDeque::from([start]);
        while let Some(u) = queue.pop_front() {
            for &i in &self.incident[u] {
                let edge = &self.snapshot.edges[i];
                let v = if edge.source == u {
                    edge.target
                } else if directed {
                    continue;
                } else {
                    edge.source
                };
                if v == start || prev[v].is_some() {
                    continue;
                }
                prev[v] = Some((u, edge));
                if v == goal {
                    let mut steps = Vec::new();
                    let mut to = goal;
                    while let Some((from, edge)) = prev[to] {
                        steps.push(Step { from, to, edge });
                        to = from;
                    }
                    steps.reverse();
                    return Ok(Some(steps));
                }
                queue.push_back(v);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GraphBuilder;

    #[test]
    fn attachment_filter_applies_to_a_zero_hop_path() {
        let mut graph = GraphBuilder::default();
        let image = graph.ensure_node("image.png", |p| {
            (GraphNodeKind::Attachment, p.into(), vec![])
        });
        let snapshot = graph.finish();
        assert!(matches!(
            snapshot.query(false).path(image, image, false),
            Err(Excluded)
        ));
        assert!(
            snapshot
                .query(true)
                .path(image, image, false)
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }
}

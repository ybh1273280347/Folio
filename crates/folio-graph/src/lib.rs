//! Folio knowledge graph snapshots and projections.
mod layout;
pub mod query;
pub use layout::{DEFAULT_WARMUP_STEPS, GraphSimulation, SYNC_WARMUP_MAX_NODES};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphNodeKind {
    Markdown,
    Canvas,
    Unresolved,
    Attachment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GraphEdgeKind {
    MarkdownLink,
    MarkdownImage,
    MarkdownDef,
    CanvasAnchor,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphColorMode {
    #[default]
    Folder,
    Tag,
    Kind,
}

#[derive(Clone, Debug)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub rel_path: String,
    pub folder: String,
    pub kind: GraphNodeKind,
    pub tags: Vec<(String, u8)>,
    pub in_degree: usize,
    pub out_degree: usize,
    pub total_degree: usize,
}

#[derive(Clone, Debug)]
pub struct GraphEdge {
    pub source: usize,
    pub target: usize,
    pub kind: GraphEdgeKind,
    pub label: String,
    pub first_line: Option<usize>,
    pub first_node_id: Option<String>,
    pub weight: usize,
}

#[derive(Clone, Debug)]
pub struct GraphFilter {
    pub show_canvas: bool,
    pub show_unresolved: bool,
    pub show_attachments: bool,
    pub only_orphans: bool,
    pub only_connected: bool,
    pub color_mode: GraphColorMode,
    pub search_query: String,
    pub focus_center: Option<String>,
    pub focus_depth: u8,
}

impl Default for GraphFilter {
    fn default() -> Self {
        Self {
            show_canvas: true,
            show_unresolved: true,
            show_attachments: false,
            only_orphans: false,
            only_connected: false,
            color_mode: GraphColorMode::Folder,
            search_query: String::new(),
            focus_center: None,
            focus_depth: 1,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GraphSnapshot {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    id_lookup: HashMap<String, usize>,
}

#[derive(Clone, Debug, Default)]
pub struct VisibleGraph {
    pub node_visible: Vec<bool>,
    pub visible_nodes: Vec<usize>,
    pub visible_edges: Vec<usize>,
    pub visible_in_degree: Vec<usize>,
    pub visible_out_degree: Vec<usize>,
    pub matched_nodes: HashSet<usize>,
    pub ordered_matches: Vec<usize>,
    pub neighbors: Vec<Vec<usize>>,
    focus_parent: Vec<Option<usize>>,
    pub focus_center: Option<usize>,
    // Drawing and hit testing must curve the same edges after filtering.
    pub directed_pairs: HashSet<(usize, usize)>,
}

impl VisibleGraph {
    pub fn node_radius(&self, index: usize, kind: GraphNodeKind) -> f32 {
        let base = match kind {
            GraphNodeKind::Canvas => 5.7,
            GraphNodeKind::Unresolved => 4.0,
            GraphNodeKind::Attachment => 3.7,
            GraphNodeKind::Markdown => 4.5,
        };
        let degree = self.visible_in_degree[index] + self.visible_out_degree[index];
        (base + (degree as f32).sqrt() * 1.8).min(13.0)
    }
}

pub fn normalize_rel_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    trimmed.trim_start_matches("./").to_owned()
}

pub fn canonical_key(rel_path: &str) -> String {
    path_key(normalize_rel_path(rel_path))
}

fn path_key(normalized: String) -> String {
    if cfg!(windows) {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

#[derive(Default)]
pub struct GraphBuilder {
    nodes: Vec<GraphNode>,
    id_lookup: HashMap<String, usize>,
    edges: BTreeMap<(usize, usize, GraphEdgeKind), GraphEdge>,
}

impl GraphBuilder {
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn node_index(&self, path: &str) -> Option<usize> {
        self.id_lookup.get(&canonical_key(path)).copied()
    }

    /// Resolve metadata only on first insertion, so indexed links never
    /// overwrite the classification or original spelling of a listed file.
    pub fn ensure_node(
        &mut self,
        path: &str,
        metadata: impl FnOnce(&str) -> (GraphNodeKind, String, Vec<(String, u8)>),
    ) -> usize {
        let rel_path = normalize_rel_path(path);
        let id = path_key(rel_path.clone());
        let index = self.nodes.len();
        *self.id_lookup.entry(id.clone()).or_insert_with(|| {
            let (kind, label, tags) = metadata(&rel_path);
            let folder = rel_path
                .split_once('/')
                .map_or("", |(first, _)| first)
                .to_owned();
            self.nodes.push(GraphNode {
                id,
                label,
                rel_path,
                folder,
                kind,
                tags,
                in_degree: 0,
                out_degree: 0,
                total_degree: 0,
            });
            index
        })
    }

    pub fn add_edge(
        &mut self,
        source: usize,
        target: usize,
        kind: GraphEdgeKind,
        label: String,
        first_line: Option<usize>,
        first_node_id: Option<String>,
    ) {
        if source == target {
            return;
        }
        self.edges
            .entry((source, target, kind))
            .and_modify(|e| {
                e.weight += 1;
                if e.label.is_empty() && !label.is_empty() {
                    e.label = label.clone();
                }
                if e.first_line.is_none() && first_line.is_some() {
                    e.first_line = first_line;
                }
                if e.first_node_id.is_none() && first_node_id.is_some() {
                    e.first_node_id = first_node_id.clone();
                }
            })
            .or_insert(GraphEdge {
                source,
                target,
                kind,
                label,
                first_line,
                first_node_id,
                weight: 1,
            });
    }

    pub fn finish(self) -> GraphSnapshot {
        let Self {
            mut nodes,
            id_lookup,
            edges,
        } = self;
        let edges: Vec<_> = edges.into_values().collect();
        for edge in &edges {
            nodes[edge.source].out_degree += 1;
            nodes[edge.target].in_degree += 1;
        }
        for node in &mut nodes {
            node.total_degree = node.in_degree + node.out_degree;
        }

        GraphSnapshot {
            nodes,
            edges,
            id_lookup,
        }
    }
}

impl GraphSnapshot {
    pub fn node_index(&self, rel_path: &str) -> Option<usize> {
        let key = canonical_key(rel_path);
        self.id_lookup.get(&key).copied()
    }

    pub fn compute_visible(&self, filter: &GraphFilter) -> VisibleGraph {
        let n = self.nodes.len();
        let mut node_visible = vec![false; n];
        for (i, node) in self.nodes.iter().enumerate() {
            node_visible[i] = match node.kind {
                GraphNodeKind::Markdown => true,
                GraphNodeKind::Canvas => filter.show_canvas,
                GraphNodeKind::Unresolved => filter.show_unresolved,
                GraphNodeKind::Attachment => filter.show_attachments,
            };
        }

        let mut visible_in_degree = vec![0usize; n];
        let mut visible_out_degree = vec![0usize; n];
        let mut visible_edges = Vec::new();
        let mut neighbors = vec![Vec::new(); n];

        for (ei, edge) in self.edges.iter().enumerate() {
            if !node_visible[edge.source] || !node_visible[edge.target] {
                continue;
            }
            if !filter.show_attachments && edge.kind == GraphEdgeKind::MarkdownImage {
                continue;
            }
            visible_edges.push(ei);
            neighbors[edge.source].push(edge.target);
            neighbors[edge.target].push(edge.source);
        }

        let mut focus_parent = Vec::new();
        let focus_center = filter
            .focus_center
            .as_ref()
            .and_then(|key| self.id_lookup.get(key))
            .copied();
        if let Some(center) = focus_center
            && node_visible[center]
        {
            focus_parent.resize(n, None);
            node_visible.fill(false);
            node_visible[center] = true;
            // The radial layout chooses the lowest-index first-hop parent on ties.
            neighbors[center].sort_unstable();
            neighbors[center].dedup();
            for &v in &neighbors[center] {
                node_visible[v] = true;
                focus_parent[v] = Some(center);
            }
            if filter.focus_depth >= 2 {
                for &u in &neighbors[center] {
                    for &v in &neighbors[u] {
                        if !node_visible[v] {
                            node_visible[v] = true;
                            focus_parent[v] = Some(u);
                        }
                    }
                }
            }
            visible_edges.retain(|&ei| {
                let edge = &self.edges[ei];
                node_visible[edge.source] && node_visible[edge.target]
            });
            for (i, list) in neighbors.iter_mut().enumerate() {
                if node_visible[i] {
                    list.retain(|&v| node_visible[v]);
                } else {
                    list.clear();
                }
            }
        }
        for &ei in &visible_edges {
            let edge = &self.edges[ei];
            visible_out_degree[edge.source] += 1;
            visible_in_degree[edge.target] += 1;
        }
        if focus_parent.is_empty() && filter.only_orphans {
            for i in 0..n {
                if !node_visible[i] {
                    continue;
                }
                let deg = visible_in_degree[i] + visible_out_degree[i];
                if deg > 0 || self.nodes[i].kind == GraphNodeKind::Unresolved {
                    node_visible[i] = false;
                }
            }
            visible_edges.clear();
            for list in &mut neighbors {
                list.clear();
            }
        } else if focus_parent.is_empty() && filter.only_connected {
            for i in 0..n {
                if !node_visible[i] {
                    continue;
                }
                if visible_in_degree[i] + visible_out_degree[i] == 0 {
                    node_visible[i] = false;
                }
            }
        }
        for list in &mut neighbors {
            list.sort_unstable();
            list.dedup();
        }

        let mut visible_nodes = Vec::new();
        for (i, &vis) in node_visible.iter().enumerate() {
            if vis {
                visible_nodes.push(i);
            }
        }

        let query = filter.search_query.trim().to_lowercase();
        let mut matched_nodes = HashSet::new();
        let mut ordered_matches = Vec::new();
        if !query.is_empty() {
            for &ni in &visible_nodes {
                let node = &self.nodes[ni];
                let matches = node.label.to_lowercase().contains(&query)
                    || node.rel_path.to_lowercase().contains(&query)
                    || node
                        .tags
                        .iter()
                        .any(|(t, _)| t.to_lowercase().contains(&query));
                if matches {
                    matched_nodes.insert(ni);
                    ordered_matches.push(ni);
                }
            }
            ordered_matches.sort_by(|&a, &b| {
                let da = visible_in_degree[a] + visible_out_degree[a];
                let db = visible_in_degree[b] + visible_out_degree[b];
                db.cmp(&da)
                    .then_with(|| self.nodes[a].label.cmp(&self.nodes[b].label))
            });
        }

        let directed_pairs = visible_edges
            .iter()
            .map(|&ei| {
                let edge = &self.edges[ei];
                (edge.source, edge.target)
            })
            .collect();
        VisibleGraph {
            node_visible,
            visible_nodes,
            visible_edges,
            visible_in_degree,
            visible_out_degree,
            matched_nodes,
            ordered_matches,
            neighbors,
            directed_pairs,
            focus_parent,
            focus_center,
        }
    }
}

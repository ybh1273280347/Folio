//! Graph tool parameters, result ordering and JSON protocol.

use folio_graph::query::QueryGraph;
use folio_graph::{GraphEdge, GraphEdgeKind, GraphNodeKind, GraphSnapshot, normalize_rel_path};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cmp::Reverse;

pub(crate) struct Failure {
    code: &'static str,
    message: String,
}

impl Failure {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn result(self) -> Value {
        json!({
            "status": "error",
            "error": {
                "code": self.code,
                "message": self.message,
                "retryable": false
            }
        })
    }
}

#[derive(Deserialize)]
#[serde(transparent)]
pub(crate) struct GraphQuery(GraphToolOp);

impl GraphQuery {
    pub(crate) fn execute<'a>(self, snapshot: &'a GraphSnapshot, graphs: &mut [Option<QueryGraph<'a>>; 2]) -> Result<Value, Failure> {
        // The attachment filter determines the adjacency lists, independent of depth and direction.
        let attachments = match &self.0 {
            GraphToolOp::Neighbors { params } => params.include_attachments,
            GraphToolOp::Path { params } => params.include_attachments,
            GraphToolOp::Overview { params } => params.include_attachments,
        };
        let graph = graphs[attachments as usize].get_or_insert_with(|| snapshot.query(attachments));
        match self.0 {
            GraphToolOp::Neighbors { params } => execute_neighbors(snapshot, graph, params),
            GraphToolOp::Overview { params } => execute_overview(snapshot, graph, params),
            GraphToolOp::Path { params } => execute_path(snapshot, graph, params),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum GraphToolOp {
    Neighbors {
        params: NeighborsParams,
    },
    Overview {
        #[serde(default)]
        params: OverviewParams,
    },
    Path {
        params: PathParams,
    },
}

#[derive(Deserialize)]
struct NeighborsParams {
    path: String,
    #[serde(default = "default_depth")]
    depth: u8,
    #[serde(default)]
    include_attachments: bool,
}

#[derive(Default, Deserialize)]
struct OverviewParams {
    #[serde(default)]
    include_attachments: bool,
    #[serde(default = "default_limit")]
    limit: usize,
}

#[derive(Deserialize)]
struct PathParams {
    from_path: String,
    to_path: String,
    #[serde(default)]
    directed: bool,
    #[serde(default)]
    include_attachments: bool,
}

fn default_depth() -> u8 {
    1
}

fn default_limit() -> usize {
    20
}

fn kind_str(kind: GraphNodeKind) -> &'static str {
    match kind {
        GraphNodeKind::Markdown => "markdown",
        GraphNodeKind::Canvas => "canvas",
        GraphNodeKind::Unresolved => "unresolved",
        GraphNodeKind::Attachment => "attachment",
    }
}

fn edge_kind_str(kind: GraphEdgeKind) -> &'static str {
    match kind {
        GraphEdgeKind::MarkdownLink => "markdown_link",
        GraphEdgeKind::MarkdownImage => "markdown_image",
        GraphEdgeKind::MarkdownDef => "markdown_definition",
        GraphEdgeKind::CanvasAnchor => "canvas_anchor",
    }
}

fn node_summary(snapshot: &GraphSnapshot, graph: &QueryGraph, idx: usize) -> Value {
    let in_deg = graph.in_degree(idx);
    let out_deg = graph.degree(idx) - in_deg;
    let node = &snapshot.nodes[idx];
    let tags: Vec<&str> = node.tags.iter().map(|(name, _)| name.as_str()).collect();
    json!({
        "path": node.rel_path,
        "title": node.label,
        "kind": kind_str(node.kind),
        "folder": node.folder,
        "tags": tags,
        "in_degree": in_deg,
        "out_degree": out_deg,
        "total_degree": in_deg + out_deg
    })
}

fn execute_neighbors(snapshot: &GraphSnapshot, graph: &QueryGraph, params: NeighborsParams) -> Result<Value, Failure> {
    let norm = normalize_rel_path(params.path.trim_start_matches('/'));
    if norm.is_empty() {
        return Err(Failure::new("invalid_request", "path 不能为空。"));
    }
    let Some(center_idx) = snapshot.node_index(&norm) else {
        return Err(Failure::new(
            "node_not_found",
            format!("未在图谱索引中找到文件：{norm}"),
        ));
    };
    let neighbors = graph
        .neighbors(center_idx, params.depth)
        .map_err(|_| Failure::new("node_not_found", format!("当前筛选不包含该节点：{norm}")))?;
    let describe = |edge: &GraphEdge, index: usize| {
        let node = &snapshot.nodes[index];
        json!({
            "path": node.rel_path,
            "title": node.label,
            "kind": kind_str(node.kind),
            "edge_kind": edge_kind_str(edge.kind),
            "label": edge.label,
            "line": edge.first_line,
            "node_id": edge.first_node_id,
            "weight": edge.weight,
            "tags": node.tags.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>()
        })
    };
    let inbound: Vec<_> = neighbors
        .inbound
        .into_iter()
        .map(|e| describe(e, e.source))
        .collect();
    let outbound: Vec<_> = neighbors
        .outbound
        .into_iter()
        .map(|e| describe(e, e.target))
        .collect();
    let mut entries: Vec<_> = neighbors.two_hop.into_iter().collect();
    entries.sort_by_key(|&(i, _)| (Reverse(graph.degree(i)), &snapshot.nodes[i].rel_path));
    let two_hop: Vec<_> = entries
        .into_iter()
        .map(|(i, mut via)| {
            via.sort_unstable();
            let mut summary = node_summary(snapshot, graph, i);
            summary["via"] = json!(via);
            summary
        })
        .collect();
    Ok(json!({
        "status": "ok",
        "center": node_summary(snapshot, graph, center_idx),
        "inbound": inbound,
        "outbound": outbound,
        "two_hop": two_hop
    }))
}

fn execute_overview(snapshot: &GraphSnapshot, graph: &QueryGraph, params: OverviewParams) -> Result<Value, Failure> {
    let limit = params.limit.clamp(1, 100);
    let mut overview = graph.overview();
    overview
        .hubs
        .sort_by_key(|&i| (Reverse(graph.degree(i)), &snapshot.nodes[i].rel_path));
    overview
        .orphans
        .sort_by_key(|&i| &snapshot.nodes[i].rel_path);
    overview
        .unresolved
        .sort_by_key(|&(i, _)| (Reverse(graph.in_degree(i)), &snapshot.nodes[i].rel_path));
    let summaries = |indices: &[usize]| {
        indices
            .iter()
            .take(limit)
            .map(|&i| node_summary(snapshot, graph, i))
            .collect::<Vec<_>>()
    };
    let hubs = summaries(&overview.hubs);
    let orphans = summaries(&overview.orphans);
    let unresolved: Vec<_> = overview
        .unresolved
        .iter_mut()
        .take(limit)
        .map(|(i, refs)| {
            refs.sort_unstable();
            let node = &snapshot.nodes[*i];
            json!({
                "path": node.rel_path,
                "title": node.label,
                "in_degree": graph.in_degree(*i),
                "referenced_by": refs
            })
        })
        .collect();

    Ok(json!({
        "status": "ok",
        "summary": {
            "markdown_count": overview.markdown_count,
            "canvas_count": overview.canvas_count,
            "unresolved_count": overview.unresolved.len(),
            "orphan_count": overview.orphans.len(),
            "edge_count": overview.edge_count
        },
        "hubs": hubs,
        "orphans": orphans,
        "unresolved": unresolved
    }))
}

fn execute_path(snapshot: &GraphSnapshot, graph: &QueryGraph, params: PathParams) -> Result<Value, Failure> {
    let from_norm = normalize_rel_path(params.from_path.trim_start_matches('/'));
    let to_norm = normalize_rel_path(params.to_path.trim_start_matches('/'));
    if from_norm.is_empty() || to_norm.is_empty() {
        return Err(Failure::new(
            "invalid_request",
            "from_path 与 to_path 不能为空。",
        ));
    }
    let Some(start) = snapshot.node_index(&from_norm) else {
        return Err(Failure::new(
            "node_not_found",
            format!("未在图谱索引中找到起点文件：{from_norm}"),
        ));
    };
    let Some(goal) = snapshot.node_index(&to_norm) else {
        return Err(Failure::new(
            "node_not_found",
            format!("未在图谱索引中找到终点文件：{to_norm}"),
        ));
    };
    let Some(chain) = graph
        .path(start, goal, params.directed)
        .map_err(|_| Failure::new("node_not_found", "当前筛选不包含起点或终点。"))?
    else {
        return Ok(json!({
            "status": "ok",
            "connected": false,
            "hops": null,
            "nodes": [],
            "steps": []
        }));
    };
    let mut nodes_out = Vec::with_capacity(chain.len() + 1);
    nodes_out.push(node_summary(snapshot, graph, start));
    let mut steps = Vec::with_capacity(chain.len());
    for step in chain {
        let (u, v, edge) = (step.from, step.to, step.edge);
        nodes_out.push(node_summary(snapshot, graph, v));
        let dir = if u == edge.source {
            "outbound"
        } else {
            "inbound"
        };
        steps.push(json!({
            "from": snapshot.nodes[u].rel_path,
            "to": snapshot.nodes[v].rel_path,
            "direction": dir,
            "edge_kind": edge_kind_str(edge.kind),
            "label": edge.label,
            "line": edge.first_line,
            "node_id": edge.first_node_id
        }));
    }

    Ok(json!({
        "status": "ok",
        "connected": true,
        "hops": steps.len(),
        "nodes": nodes_out,
        "steps": steps
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_bridge_wrapped_params() {
        let n: GraphQuery = serde_json::from_value(json!({
            "operation": "neighbors",
            "params": { "path": "concepts/双链与知识图谱.md", "depth": 2 }
        }))
        .unwrap();
        assert!(
            matches!(n.0, GraphToolOp::Neighbors { params } if params.path == "concepts/双链与知识图谱.md" && params.depth == 2)
        );

        let o: GraphQuery = serde_json::from_value(json!({
            "operation": "overview",
            "params": { "include_attachments": false, "limit": 100 }
        }))
        .unwrap();
        assert!(matches!(o.0, GraphToolOp::Overview { params } if params.limit == 100));

        let p: GraphQuery = serde_json::from_value(json!({
            "operation": "path",
            "params": { "from_path": "papers/a.md", "to_path": "concepts/b.md" }
        }))
        .unwrap();
        assert!(
            matches!(p.0, GraphToolOp::Path { params } if params.from_path == "papers/a.md" && params.to_path == "concepts/b.md")
        );
    }
}

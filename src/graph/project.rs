//! Graph data extraction from Markdown/Canvas SQLite link indices, files, and tags.

use crate::{
    canvas::index as canvas_index,
    files::{self, FileKind, ProjectFile},
    markdown::links::{self as markdown_links, MarkdownLinkKind},
    tags::Snapshot as TagSnapshot,
};
use folio_graph::{GraphBuilder, GraphEdgeKind, GraphNodeKind, GraphSnapshot, normalize_rel_path};
use std::{collections::HashMap, path::Path};

fn node_label_for(rel_path: &str, kind: GraphNodeKind) -> String {
    let p = Path::new(rel_path);
    match kind {
        GraphNodeKind::Markdown | GraphNodeKind::Canvas | GraphNodeKind::Unresolved => {
            if matches!(
                files::document_kind(p),
                Some(FileKind::Markdown | FileKind::Canvas)
            ) {
                p.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| rel_path.to_owned())
            } else {
                p.file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rel_path.to_owned())
            }
        }
        GraphNodeKind::Attachment => p
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.to_owned()),
    }
}

fn classify_node_path(path: &str) -> GraphNodeKind {
    match files::document_kind(Path::new(path)) {
        Some(FileKind::Markdown) => GraphNodeKind::Markdown,
        Some(FileKind::Canvas) => GraphNodeKind::Canvas,
        _ => GraphNodeKind::Attachment,
    }
}

fn collect_tags_for_path(
    path: &str,
    tag_snapshot: &TagSnapshot,
    tag_map: &HashMap<&str, (&str, u8)>,
) -> Vec<(String, u8)> {
    tag_snapshot
        .assigned
        .get(path)
        .map(|ids| {
            ids.iter()
                .filter_map(|id| {
                    tag_map
                        .get(id.as_str())
                        .map(|(name, color)| ((*name).to_owned(), *color))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn project_graph(
    db_path: Option<&Path>,
    project_files: &[ProjectFile],
    tag_snapshot: &TagSnapshot,
    loose_open_paths: &[String],
) -> Result<GraphSnapshot, String> {
    let tag_map: HashMap<&str, (&str, u8)> = tag_snapshot
        .tags
        .iter()
        .map(|t| (t.id.as_str(), (t.name.as_str(), t.color)))
        .collect();

    let mut graph = GraphBuilder::default();

    let loose_paths = if project_files.is_empty() {
        loose_open_paths
    } else {
        &[]
    };
    let project_paths = project_files.iter().map(|file| file.path.as_str());
    for path in project_paths.chain(loose_paths.iter().map(String::as_str)) {
        graph.ensure_node(path, |norm| {
            let kind = classify_node_path(path);
            // Standalone tag assignments use the original native absolute path.
            (
                kind,
                node_label_for(norm, kind),
                collect_tags_for_path(path, tag_snapshot, &tag_map),
            )
        });
    }

    // Only listed files can originate edges. Targets added from the index can be missing.
    let source_count = graph.node_count();

    if let Some(db) = db_path {
        crate::storage::with_metadata_db(
            db,
            false,
            crate::storage::meta_schema::NONE,
            |_| Ok(()),
            |conn| -> Result<(), String> {
                // Both link tables must come from the same SQLite read snapshot.
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                let mut add_link = |source: String, target: String, kind, label, line, node| {
                    let source = normalize_rel_path(&source);
                    let target = normalize_rel_path(&target);
                    if source.is_empty() || target.is_empty() {
                        return;
                    }
                    let Some(source_index) = graph.node_index(&source).filter(|&i| i < source_count) else {
                        return;
                    };
                    let target_index = graph.ensure_node(&target, |norm| {
                        let target_kind = match kind {
                            GraphEdgeKind::MarkdownLink | GraphEdgeKind::CanvasAnchor => {
                                GraphNodeKind::Unresolved
                            }
                            _ if classify_node_path(&target) != GraphNodeKind::Attachment => {
                                GraphNodeKind::Unresolved
                            }
                            _ => GraphNodeKind::Attachment,
                        };
                        (
                            target_kind,
                            node_label_for(norm, target_kind),
                            collect_tags_for_path(&target, tag_snapshot, &tag_map),
                        )
                    });
                    graph.add_edge(source_index, target_index, kind, label, line, node);
                };
                markdown_links::visit_active_links(&tx, |source, target, label, line, kind| {
                    let edge_kind = match kind {
                        MarkdownLinkKind::Link => GraphEdgeKind::MarkdownLink,
                        MarkdownLinkKind::Image => GraphEdgeKind::MarkdownImage,
                        MarkdownLinkKind::Definition => GraphEdgeKind::MarkdownDef,
                    };
                    add_link(source, target, edge_kind, label, Some(line), None);
                })
                .map_err(|e| e.to_string())?;
                canvas_index::visit_active_links(&tx, |source, target, node, label| {
                    let node = (!node.is_empty()).then_some(node);
                    add_link(
                        source,
                        target,
                        GraphEdgeKind::CanvasAnchor,
                        label,
                        None,
                        node,
                    );
                })
                .map_err(|e| e.to_string())?;
                tx.commit().map_err(|e| e.to_string())?;
                Ok(())
            },
        )?;
    }

    Ok(graph.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::links::sync_markdown_links;
    use folio_canvas::{Element, ElementStyle, KnowledgeAnchor, Scene, SceneFile, WPoint};
    use folio_graph::{GraphFilter, canonical_key};
    use tempfile::TempDir;

    #[test]
    fn builds_combined_markdown_canvas_and_unresolved_graph() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let db_path = root.join(".folio").join("metadata.sqlite3");

        let note_a = root.join("notes/a.md");
        let note_b = root.join("notes/b.md");
        let orphan = root.join("notes/orphan.md");
        std::fs::create_dir_all(note_a.parent().unwrap()).unwrap();
        std::fs::write(
            &note_a,
            "See [B](b.md#intro) and [Missing](missing.md) and ![pic](../assets/pic.png).",
        )
        .unwrap();
        std::fs::write(&note_b, "# Intro\nBack to [A](a.md).").unwrap();
        std::fs::write(&orphan, "Standalone note.").unwrap();

        sync_markdown_links(
            &db_path,
            "notes/a.md",
            &std::fs::read_to_string(&note_a).unwrap(),
            &note_a,
        )
        .unwrap();
        sync_markdown_links(
            &db_path,
            "notes/b.md",
            &std::fs::read_to_string(&note_b).unwrap(),
            &note_b,
        )
        .unwrap();

        let mut canvas_scene = Scene::new();
        let card_id = canvas_scene.add(Element::new_note_card(
            WPoint::new(0.0, 0.0),
            KnowledgeAnchor::MarkdownFile {
                path: "notes/b.md".into(),
            },
            Some("Anchor to B".into()),
            ElementStyle::default(),
        ));
        let canvas_doc = SceneFile::new(&canvas_scene, Default::default(), false, None);
        crate::canvas::index::sync_canvas_links(&db_path, "maps/overview.canvas", &canvas_doc)
            .unwrap();

        let files = vec![
            ProjectFile {
                kind: FileKind::Markdown,
                path: "notes/a.md".into(),
            },
            ProjectFile {
                kind: FileKind::Markdown,
                path: "notes/b.md".into(),
            },
            ProjectFile {
                kind: FileKind::Markdown,
                path: "notes/orphan.md".into(),
            },
            ProjectFile {
                kind: FileKind::Canvas,
                path: "maps/overview.canvas".into(),
            },
            ProjectFile {
                kind: FileKind::Image,
                path: "assets/pic.png".into(),
            },
        ];
        let snap = project_graph(Some(&db_path), &files, &TagSnapshot::default(), &[]).unwrap();

        assert!(snap.node_index("notes/a.md").is_some());
        assert!(snap.node_index("maps/overview.canvas").is_some());
        let missing_idx = snap
            .node_index("notes/missing.md")
            .expect("unresolved link node");
        assert_eq!(snap.nodes[missing_idx].kind, GraphNodeKind::Unresolved);

        // Default filter hides attachments but shows markdown, canvas, and unresolved links.
        let default_vis = snap.compute_visible(&GraphFilter::default());
        assert_eq!(default_vis.visible_nodes.len(), 5);
        assert_eq!(default_vis.visible_edges.len(), 4);

        // Only-orphans filter isolates standalone notes.
        let orphan_vis = snap.compute_visible(&GraphFilter {
            only_orphans: true,
            ..Default::default()
        });
        assert_eq!(orphan_vis.visible_nodes.len(), 1);
        assert_eq!(
            snap.nodes[orphan_vis.visible_nodes[0]].rel_path,
            "notes/orphan.md"
        );

        // Only-connected filter hides standalone notes while keeping linked nodes and edges.
        let connected_vis = snap.compute_visible(&GraphFilter {
            only_connected: true,
            ..Default::default()
        });
        assert_eq!(connected_vis.visible_nodes.len(), 4);
        assert_eq!(connected_vis.visible_edges.len(), 4);
        let orphan_idx = snap.node_index("notes/orphan.md").unwrap();
        assert!(!connected_vis.node_visible[orphan_idx]);

        // Local 1-hop focus around `maps/overview.canvas` includes only itself and `notes/b.md`.
        let focus_1 = snap.compute_visible(&GraphFilter {
            focus_center: Some(canonical_key("maps/overview.canvas")),
            focus_depth: 1,
            ..Default::default()
        });
        assert_eq!(focus_1.visible_nodes.len(), 2);
        assert_eq!(focus_1.visible_edges.len(), 1);
        let canvas_edge = &snap.edges[focus_1.visible_edges[0]];
        let card_id_str = card_id.to_string();
        assert_eq!(
            canvas_edge.first_node_id.as_deref(),
            Some(card_id_str.as_str())
        );

        // Local 2-hop focus from `maps/overview.canvas` reaches `notes/a.md` via `notes/b.md`,
        // while keeping `notes/orphan.md` excluded.
        let focus_2 = snap.compute_visible(&GraphFilter {
            focus_center: Some(canonical_key("maps/overview.canvas")),
            focus_depth: 2,
            ..Default::default()
        });
        assert!(focus_2.visible_nodes.len() >= 3);
        let orphan_idx = snap.node_index("notes/orphan.md").unwrap();
        assert!(!focus_2.node_visible[orphan_idx]);
    }

    #[test]
    fn skips_old_outgoing_links_from_a_missing_note() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let db = root.join("metadata.sqlite3");
        let live = root.join("live.md");
        let removed = root.join("removed.md");
        std::fs::write(&live, "[Removed](removed.md)").unwrap();
        std::fs::write(&removed, "[Old target](old-target.md)").unwrap();
        sync_markdown_links(&db, "live.md", "[Removed](removed.md)", &live).unwrap();
        sync_markdown_links(&db, "removed.md", "[Old target](old-target.md)", &removed).unwrap();
        std::fs::remove_file(removed).unwrap();

        let files = [ProjectFile {
            kind: FileKind::Markdown,
            path: "live.md".into(),
        }];
        let snapshot = project_graph(Some(&db), &files, &TagSnapshot::default(), &[]).unwrap();
        let missing = &snapshot.nodes[snapshot.node_index("removed.md").unwrap()];
        assert_eq!(missing.kind, GraphNodeKind::Unresolved);
        assert_eq!((missing.in_degree, missing.out_degree), (1, 0));
        assert!(snapshot.node_index("old-target.md").is_none());
    }
}

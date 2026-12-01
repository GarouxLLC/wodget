//! Paragraph and container commands. Table cells retain their inline-only contract.
use super::{inline::*, *};
impl Model {
    pub fn toggle_task(&mut self, id: &str) -> Result<Change, EditError> {
        let path = self.paths.get(id).ok_or(EditError::Selection)?.clone();
        let item = at(&self.root, &path)?;
        if item.kind != "task_item" {
            return Err(EditError::UnsupportedContext);
        }
        let mut leaf = item;
        while let Some(child) = leaf.children.first() {
            leaf = child;
        }
        let caret = Position {
            id: leaf.id.clone(),
            offset: 0,
        };
        let mut attrs = item.attrs.clone();
        attrs["checked"] = json!(!attrs["checked"].as_bool().ok_or(EditError::InvalidInput)?);
        let next = Node::make(item.id.clone(), &item.kind, attrs, item.children.clone())?;
        let mut work = 1;
        let root = replace(&self.root, &path, next, &mut work)?;
        self.accept(root, false)?;
        Ok(Change {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            touched_nodes: work,
        })
    }
    pub fn insert_paragraph(&mut self, selection: &Selection) -> Result<Change, EditError> {
        let (path, from, to) = self.inline_span(selection)?;
        if path.is_empty() {
            return Err(EditError::UnsupportedContext);
        }
        let block = at(&self.root, &path)?.clone();
        let parent_path = &path[..path.len() - 1];
        let parent = at(&self.root, parent_path)?.clone();
        if parent.kind == "table_cell" {
            return Err(EditError::UnsupportedContext);
        }
        let total = block.children.iter().map(|n| inline_len(n)).sum();
        if total == 0
            && (parent.kind == "blockquote"
                || matches!(parent.kind.as_str(), "list_item" | "task_item")
                    && parent.children.len() == 1)
        {
            return self.exit_empty(&path);
        }
        let left = self.slice_runs(&block.children, 0, from)?;
        let mut right = self.slice_runs(&block.children, to, total)?;
        for node in &mut right {
            if left.iter().any(|n| n.id == node.id) {
                *node = Node::make(
                    self.fresh(),
                    &node.kind,
                    node.attrs.clone(),
                    node.children.clone(),
                )?;
            }
        }
        let left = Node::make(block.id.clone(), &block.kind, block.attrs.clone(), left)?;
        let right = Node::make(self.fresh(), "paragraph", json!({}), right)?;
        let caret = inline_position(&right, 0)?;
        let i = path[path.len() - 1];
        let (replace_path, replacement) =
            if matches!(parent.kind.as_str(), "list_item" | "task_item") {
                let list_path = &parent_path[..parent_path.len() - 1];
                let item_index = parent_path[parent_path.len() - 1];
                let mut a = parent.children[..i].to_vec();
                a.push(left);
                let mut b = vec![right];
                b.extend_from_slice(&parent.children[i + 1..]);
                let a = Node::make(parent.id.clone(), &parent.kind, parent.attrs.clone(), a)?;
                let b = Node::make(
                    self.fresh(),
                    &parent.kind,
                    if parent.kind == "task_item" {
                        json!({"checked":false})
                    } else {
                        json!({})
                    },
                    b,
                )?;
                let list = at(&self.root, list_path)?;
                let mut items = list.children.clone();
                items.splice(item_index..=item_index, [a, b]);
                (
                    list_path.to_vec(),
                    Node::make(list.id.clone(), &list.kind, list.attrs.clone(), items)?,
                )
            } else {
                let mut children = parent.children.clone();
                children.splice(i..=i, [left, right]);
                (
                    parent_path.to_vec(),
                    Node::make(
                        parent.id.clone(),
                        &parent.kind,
                        parent.attrs.clone(),
                        children,
                    )?,
                )
            };
        let mut work = 5;
        let root = replace(&self.root, &replace_path, replacement, &mut work)?;
        self.accept(root, true)?;
        Ok(Change {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            touched_nodes: work,
        })
    }
    fn exit_empty(&mut self, path: &[usize]) -> Result<Change, EditError> {
        let block = at(&self.root, path)?.clone();
        let parent_path = &path[..path.len() - 1];
        let quote = at(&self.root, parent_path)?.kind == "blockquote";
        let container_path = if quote {
            parent_path
        } else {
            &parent_path[..parent_path.len() - 1]
        };
        if container_path.is_empty() {
            return Err(EditError::UnsupportedContext);
        }
        let container = at(&self.root, container_path)?.clone();
        let outer_path = &container_path[..container_path.len() - 1];
        let outer = at(&self.root, outer_path)?.clone();
        let at_index = if quote {
            path[path.len() - 1]
        } else {
            parent_path[parent_path.len() - 1]
        };
        let mut replacement = vec![];
        if at_index > 0 {
            replacement.push(Node::make(
                container.id.clone(),
                &container.kind,
                container.attrs.clone(),
                container.children[..at_index].to_vec(),
            )?);
        }
        let paragraph = Node::make(block.id.clone(), "paragraph", json!({}), vec![])?;
        replacement.push(paragraph);
        if at_index + 1 < container.children.len() {
            let mut attrs = container.attrs.clone();
            if container.kind == "ordered_list" {
                attrs["start"] = json!(attrs["start"].as_u64().unwrap() + at_index as u64 + 1);
            }
            let id = if at_index == 0 {
                container.id.clone()
            } else {
                self.fresh()
            };
            replacement.push(Node::make(
                id,
                &container.kind,
                attrs,
                container.children[at_index + 1..].to_vec(),
            )?);
        }
        let mut siblings = outer.children.clone();
        let i = container_path[container_path.len() - 1];
        siblings.splice(i..=i, replacement);
        let value = Node::make(outer.id.clone(), &outer.kind, outer.attrs.clone(), siblings)?;
        let mut work = 4;
        let root = replace(&self.root, outer_path, value, &mut work)?;
        self.accept(root, true)?;
        let position = Position {
            id: block.id.clone(),
            offset: 0,
        };
        Ok(Change {
            selection: Selection {
                anchor: position.clone(),
                focus: position,
            },
            changed: true,
            touched_nodes: work,
        })
    }
    pub fn toggle_container(
        &mut self,
        position: &Position,
        kind: &str,
    ) -> Result<Change, EditError> {
        if !["bullet_list", "ordered_list", "task_list", "blockquote"].contains(&kind) {
            return Err(EditError::InvalidInput);
        }
        let path = self.inline_path(position)?;
        if path.is_empty() {
            return Err(EditError::UnsupportedContext);
        }
        if (0..path.len()).any(|i| at(&self.root, &path[..i]).is_ok_and(|n| n.kind == "table_cell"))
        {
            return Err(EditError::UnsupportedContext);
        }
        let existing = (0..path.len()).rev().find(|i| {
            at(&self.root, &path[..*i]).is_ok_and(|n| {
                if kind == "blockquote" {
                    n.kind == kind
                } else {
                    matches!(
                        n.kind.as_str(),
                        "bullet_list" | "ordered_list" | "task_list"
                    )
                }
            })
        });
        let (replace_path, replacement) = if let Some(depth) = existing {
            if depth == 0 {
                return Err(EditError::UnsupportedContext);
            }
            let container_path = &path[..depth];
            let container = at(&self.root, container_path)?.clone();
            let parent_path = &path[..depth - 1];
            let parent = at(&self.root, parent_path)?.clone();
            let idx = path[depth - 1];
            let mut siblings = parent.children.clone();
            if container.kind == kind {
                let children = if kind == "blockquote" {
                    container.children.clone()
                } else {
                    container
                        .children
                        .iter()
                        .flat_map(|item| item.children.clone())
                        .collect()
                };
                siblings.splice(idx..=idx, children);
            } else {
                let mut items = vec![];
                for item in &container.children {
                    items.push(Node::make(
                        item.id.clone(),
                        if kind == "task_list" {
                            "task_item"
                        } else {
                            "list_item"
                        },
                        if kind == "task_list" {
                            json!({"checked":false})
                        } else {
                            json!({})
                        },
                        item.children.clone(),
                    )?);
                }
                siblings[idx] = Node::make(
                    container.id.clone(),
                    kind,
                    if kind == "ordered_list" {
                        json!({"start":1})
                    } else {
                        json!({})
                    },
                    items,
                )?;
            }
            (
                parent_path.to_vec(),
                Node::make(
                    parent.id.clone(),
                    &parent.kind,
                    parent.attrs.clone(),
                    siblings,
                )?,
            )
        } else {
            let block = at(&self.root, &path)?.clone();
            let children = if kind == "blockquote" {
                vec![block]
            } else {
                vec![Node::make(
                    self.fresh(),
                    if kind == "task_list" {
                        "task_item"
                    } else {
                        "list_item"
                    },
                    if kind == "task_list" {
                        json!({"checked":false})
                    } else {
                        json!({})
                    },
                    vec![block],
                )?]
            };
            (
                path.clone(),
                Node::make(
                    self.fresh(),
                    kind,
                    if kind == "ordered_list" {
                        json!({"start":1})
                    } else {
                        json!({})
                    },
                    children,
                )?,
            )
        };
        let mut work = 4;
        let root = replace(&self.root, &replace_path, replacement, &mut work)?;
        self.accept(root, true)?;
        Ok(Change {
            selection: Selection {
                anchor: position.clone(),
                focus: position.clone(),
            },
            changed: true,
            touched_nodes: work,
        })
    }
}

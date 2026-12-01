//! Closed inline commands and selection mapping in the persistent editor tree.
use super::*;
pub(super) fn inline_len(node: &Node) -> usize {
    if node.kind == "text" {
        node.attrs["text"].as_str().unwrap().chars().count()
    } else {
        1
    }
}
pub(super) fn inline_position(block: &Node, mut offset: usize) -> Result<Position, EditError> {
    for child in &block.children {
        let n = inline_len(child);
        if offset <= n {
            return Ok(Position {
                id: child.id.clone(),
                offset,
            });
        }
        offset -= n;
    }
    if offset == 0 {
        return Ok(Position {
            id: block.id.clone(),
            offset: 0,
        });
    }
    Err(EditError::Selection)
}
impl Model {
    pub(super) fn mark_many(
        &mut self,
        selection: &Selection,
        tag: &str,
        value: Option<Value>,
        policy: &impl LinkAdmission,
    ) -> Result<Change, EditError> {
        let a = self
            .paths
            .get(&selection.anchor.id)
            .ok_or(EditError::Selection)?
            .clone();
        let b = self
            .paths
            .get(&selection.focus.id)
            .ok_or(EditError::Selection)?
            .clone();
        let reversed = (a.clone(), selection.anchor.offset) > (b.clone(), selection.focus.offset);
        let (start, end, first, last) = if reversed {
            (&b, &a, &selection.focus, &selection.anchor)
        } else {
            (&a, &b, &selection.anchor, &selection.focus)
        };
        let value = match value {
            Some(value) if tag == "link" => Some(check_link(&value, policy)?),
            Some(value) if !value.is_null() => return Err(EditError::InvalidInput),
            other => other,
        };
        let mut selected = BTreeMap::new();
        for (id, path) in self.paths.iter() {
            if path < start || path > end {
                continue;
            }
            let node = at(&self.root, path)?;
            if node.kind != "text" {
                continue;
            }
            let text = node.attrs["text"].as_str().unwrap();
            let from = if id == &first.id { first.offset } else { 0 };
            let to = if id == &last.id {
                last.offset
            } else {
                text.chars().count()
            };
            byte_offset(text, from)?;
            byte_offset(text, to)?;
            if from < to {
                selected.insert(id.clone(), (from, to));
            }
        }
        let mut mapped = BTreeMap::new();
        let mut work = 0;
        struct Context<'a> {
            selected: &'a BTreeMap<String, (usize, usize)>,
            tag: &'a str,
            value: &'a Option<Value>,
            mapped: &'a mut BTreeMap<String, (Position, Position)>,
            work: &'a mut usize,
        }
        fn walk(
            model: &mut Model,
            node: &Arc<Node>,
            context: &mut Context<'_>,
        ) -> Result<Vec<Arc<Node>>, EditError> {
            if let Some((from, to)) = context.selected.get(&node.id) {
                let text = node.attrs["text"].as_str().unwrap();
                let start = byte_offset(text, *from)?;
                let end = byte_offset(text, *to)?;
                if context.tag == "code"
                    && context.value.is_some()
                    && text[start..end].contains(['\r', '\n'])
                {
                    return Err(EditError::UnsupportedContext);
                }
                let mut marks: Vec<_> = node.attrs["marks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["tag"] != context.tag)
                    .cloned()
                    .collect();
                if let Some(value) = context.value {
                    marks.push(json!({"tag":context.tag,"value":value}));
                }
                let order = ["strong", "emphasis", "strike", "code", "link"];
                marks.sort_by_key(|m| order.iter().position(|t| m["tag"] == *t).unwrap());
                if json!(marks) == node.attrs["marks"] {
                    context.mapped.insert(
                        node.id.clone(),
                        (
                            Position {
                                id: node.id.clone(),
                                offset: *from,
                            },
                            Position {
                                id: node.id.clone(),
                                offset: *to,
                            },
                        ),
                    );
                    return Ok(vec![node.clone()]);
                }
                let mut out = vec![];
                if start > 0 {
                    out.push(Node::make(
                        node.id.clone(),
                        "text",
                        json!({"text":&text[..start],"marks":node.attrs["marks"]}),
                        vec![],
                    )?);
                }
                let middle = if start == 0 {
                    node.id.clone()
                } else {
                    model.fresh()
                };
                out.push(Node::make(
                    middle.clone(),
                    "text",
                    json!({"text":&text[start..end],"marks":marks}),
                    vec![],
                )?);
                if end < text.len() {
                    out.push(Node::make(
                        model.fresh(),
                        "text",
                        json!({"text":&text[end..],"marks":node.attrs["marks"]}),
                        vec![],
                    )?);
                }
                context.mapped.insert(
                    node.id.clone(),
                    (
                        Position {
                            id: middle.clone(),
                            offset: 0,
                        },
                        Position {
                            id: middle,
                            offset: to - from,
                        },
                    ),
                );
                *context.work += out.len();
                return Ok(out);
            }
            let mut children = vec![];
            for child in &node.children {
                children.extend(walk(model, child, context)?);
            }
            if children.len() == node.children.len()
                && children
                    .iter()
                    .zip(&node.children)
                    .all(|(a, b)| Arc::ptr_eq(a, b))
            {
                return Ok(vec![node.clone()]);
            }
            *context.work += 1;
            Ok(vec![Node::make(
                node.id.clone(),
                &node.kind,
                node.attrs.clone(),
                children,
            )?])
        }
        let previous = self.root.clone();
        let mut context = Context {
            selected: &selected,
            tag,
            value: &value,
            mapped: &mut mapped,
            work: &mut work,
        };
        let root = walk(self, &previous, &mut context)?.remove(0);
        let changed = !Arc::ptr_eq(&root, &previous);
        let start = mapped
            .get(&first.id)
            .map(|p| p.0.clone())
            .unwrap_or_else(|| first.clone());
        let end = mapped
            .get(&last.id)
            .map(|p| p.1.clone())
            .unwrap_or_else(|| last.clone());
        self.accept(root, changed)?;
        Ok(Change {
            selection: if reversed {
                Selection {
                    anchor: end,
                    focus: start,
                }
            } else {
                Selection {
                    anchor: start,
                    focus: end,
                }
            },
            changed,
            touched_nodes: work,
        })
    }
    pub fn delete(&mut self, selection: &Selection, backward: bool) -> Result<Change, EditError> {
        if selection.anchor != selection.focus {
            return self.replace_text(selection, "");
        }
        if let Some(text) = self.text(&selection.anchor.id) {
            let path = &self.paths[&selection.anchor.id];
            if at(&self.root, path)?.kind == "code_block" {
                let offset = selection.anchor.offset;
                byte_offset(text, offset)?;
                let mut range = selection.clone();
                if backward && offset > 0 {
                    range.anchor.offset -= 1;
                } else if !backward && offset < text.chars().count() {
                    range.focus.offset += 1;
                }
                return self.replace_text(&range, "");
            }
        }
        let (path, offset, _) = self.inline_span(selection)?;
        let block = at(&self.root, &path)?.clone();
        let total: usize = block.children.iter().map(|n| inline_len(n)).sum();
        if backward && offset > 0 || !backward && offset < total {
            let from = if backward { offset - 1 } else { offset };
            let to = if backward { offset } else { offset + 1 };
            return self.replace_inline(
                &Selection {
                    anchor: inline_position(&block, from)?,
                    focus: inline_position(&block, to)?,
                },
                None,
            );
        }
        if path.is_empty() {
            return Err(EditError::UnsupportedContext);
        }
        let parent_path = &path[..path.len() - 1];
        let parent = at(&self.root, parent_path)?.clone();
        let i = path[path.len() - 1];
        let other = if backward {
            i.checked_sub(1)
        } else {
            (i + 1 < parent.children.len()).then_some(i + 1)
        };
        let Some(other) = other else {
            return Ok(Change {
                selection: selection.clone(),
                changed: false,
                touched_nodes: 0,
            });
        };
        if !matches!(
            parent.children[other].kind.as_str(),
            "paragraph" | "heading"
        ) {
            return Err(EditError::UnsupportedContext);
        }
        let start = i.min(other);
        let a = &parent.children[start];
        let b = &parent.children[start + 1];
        let caret_offset = a.children.iter().map(|n| inline_len(n)).sum();
        let mut children = a.children.clone();
        children.extend(b.children.clone());
        let joined = Node::make(a.id.clone(), &a.kind, a.attrs.clone(), children)?;
        let caret = inline_position(&joined, caret_offset)?;
        let mut siblings = parent.children.clone();
        siblings.splice(start..=start + 1, [joined]);
        let replacement = Node::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            siblings,
        )?;
        let mut work = 2;
        let root = replace(&self.root, parent_path, replacement, &mut work)?;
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
    pub(super) fn inline_path(&self, position: &Position) -> Result<Vec<usize>, EditError> {
        let mut path = self
            .paths
            .get(&position.id)
            .ok_or(EditError::Selection)?
            .clone();
        loop {
            if matches!(
                at(&self.root, &path)?.kind.as_str(),
                "paragraph" | "heading"
            ) {
                return Ok(path);
            }
            if path.pop().is_none() {
                return Err(EditError::UnsupportedContext);
            }
        }
    }
    pub(super) fn inline_span(
        &self,
        selection: &Selection,
    ) -> Result<(Vec<usize>, usize, usize), EditError> {
        let path = self.inline_path(&selection.anchor)?;
        if path != self.inline_path(&selection.focus)? {
            return Err(EditError::UnsupportedContext);
        }
        let block = at(&self.root, &path)?;
        let offset = |p: &Position| -> Result<usize, EditError> {
            if p.id == block.id && block.children.is_empty() && p.offset == 0 {
                return Ok(0);
            }
            let mut total = 0;
            for child in &block.children {
                let count = inline_len(child);
                if child.id == p.id {
                    if p.offset > count {
                        return Err(EditError::Selection);
                    }
                    return Ok(total + p.offset);
                }
                total += count;
            }
            Err(EditError::Selection)
        };
        let a = offset(&selection.anchor)?;
        let b = offset(&selection.focus)?;
        Ok((path, a.min(b), a.max(b)))
    }
    pub(super) fn slice_runs(
        &mut self,
        runs: &[Arc<Node>],
        from: usize,
        to: usize,
    ) -> Result<Vec<Arc<Node>>, EditError> {
        let mut out = vec![];
        let mut offset = 0;
        for node in runs {
            let len = inline_len(node);
            let start = from.saturating_sub(offset).min(len);
            let end = to.saturating_sub(offset).min(len);
            offset += len;
            if start >= end {
                continue;
            }
            if node.kind == "text" {
                let text = node.attrs["text"].as_str().unwrap();
                let mut attrs = node.attrs.clone();
                attrs["text"] = json!(&text[byte_offset(text, start)?..byte_offset(text, end)?]);
                out.push(Node::make(node.id.clone(), "text", attrs, vec![])?);
            } else {
                out.push(node.clone());
            }
        }
        Ok(out)
    }
    pub(super) fn replace_inline(
        &mut self,
        selection: &Selection,
        insert: Option<Arc<Node>>,
    ) -> Result<Change, EditError> {
        let start = self.inline_path(&selection.anchor)?;
        let end = self.inline_path(&selection.focus)?;
        if start != end {
            return self.replace_blocks(selection, insert, start, end);
        }
        let (path, from, to) = self.inline_span(selection)?;
        let block = at(&self.root, &path)?.clone();
        let total = block.children.iter().map(|n| inline_len(n)).sum();
        let mut children = self.slice_runs(&block.children, 0, from)?;
        let inserted = insert.as_ref().map_or(0, |n| inline_len(n));
        if let Some(insert) = insert {
            children.push(insert);
        }
        let suffix = self.slice_runs(&block.children, to, total)?;
        for node in suffix {
            if children.iter().any(|n| n.id == node.id) {
                children.push(Node::make(
                    self.fresh(),
                    &node.kind,
                    node.attrs.clone(),
                    node.children.clone(),
                )?);
            } else {
                children.push(node);
            }
        }
        let next = Node::make(block.id.clone(), &block.kind, block.attrs.clone(), children)?;
        let caret = inline_position(&next, from + inserted)?;
        let mut work = next.children.len() + 1;
        let root = replace(&self.root, &path, next, &mut work)?;
        self.accept(root, true)?;
        Ok(Change {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: from != to || inserted > 0,
            touched_nodes: work,
        })
    }
    fn replace_blocks(
        &mut self,
        selection: &Selection,
        insert: Option<Arc<Node>>,
        start: Vec<usize>,
        end: Vec<usize>,
    ) -> Result<Change, EditError> {
        if start.is_empty()
            || start.len() != end.len()
            || start[..start.len() - 1] != end[..end.len() - 1]
        {
            return Err(EditError::UnsupportedContext);
        }
        let (a, b, first, last) = if start < end {
            (start, end, &selection.anchor, &selection.focus)
        } else {
            (end, start, &selection.focus, &selection.anchor)
        };
        let parent_path = &a[..a.len() - 1];
        let parent = at(&self.root, parent_path)?.clone();
        if parent.kind == "table_cell" {
            return Err(EditError::UnsupportedContext);
        }
        let from = self
            .inline_span(&Selection {
                anchor: first.clone(),
                focus: first.clone(),
            })?
            .1;
        let to = self
            .inline_span(&Selection {
                anchor: last.clone(),
                focus: last.clone(),
            })?
            .1;
        let left = at(&self.root, &a)?.clone();
        let right = at(&self.root, &b)?.clone();
        let mut children = self.slice_runs(&left.children, 0, from)?;
        let inserted = insert.as_ref().map_or(0, |n| inline_len(n));
        children.extend(insert);
        children.extend(self.slice_runs(
            &right.children,
            to,
            right.children.iter().map(|n| inline_len(n)).sum(),
        )?);
        let joined = Node::make(left.id.clone(), &left.kind, left.attrs.clone(), children)?;
        let caret = inline_position(&joined, from + inserted)?;
        let mut siblings = parent.children.clone();
        siblings.splice(a[a.len() - 1]..=b[b.len() - 1], [joined]);
        let value = Node::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            siblings,
        )?;
        let mut work = 3;
        let root = replace(&self.root, parent_path, value, &mut work)?;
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
    pub fn insert_break(&mut self, selection: &Selection) -> Result<Change, EditError> {
        let (path, _, _) = self.inline_span(selection)?;
        if at(&self.root, &path)?.kind == "heading"
            || (0..path.len())
                .any(|i| at(&self.root, &path[..i]).is_ok_and(|n| n.kind == "table_cell"))
        {
            return Err(EditError::UnsupportedContext);
        }
        let node = Node::make(self.fresh(), "hard_break", Value::Null, vec![])?;
        self.replace_inline(selection, Some(node))
    }
    pub fn insert_image(
        &mut self,
        selection: &Selection,
        key: &str,
        alt: &str,
    ) -> Result<Change, EditError> {
        if key.len() > crate::limits::document_key_bytes()
            || alt.len() > crate::limits::document_text_bytes()
        {
            return Err(EditError::Limit);
        }
        let node = Node::make(
            self.fresh(),
            "image",
            json!({"resource_key":key,"alt":alt,"caption":null}),
            vec![],
        )?;
        self.replace_inline(selection, Some(node))
    }
    pub fn insert_reference(
        &mut self,
        selection: &Selection,
        key: &str,
        label: &str,
    ) -> Result<Change, EditError> {
        if key.len() > crate::limits::document_key_bytes()
            || label.len() > crate::limits::document_label_bytes()
        {
            return Err(EditError::Limit);
        }
        let node = Node::make(
            self.fresh(),
            "reference",
            json!({"reference_key":key,"label":label}),
            vec![],
        )?;
        self.replace_inline(selection, Some(node))
    }
}

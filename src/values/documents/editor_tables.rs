//! Simple rectangular table commands. First-row headers remain an invariant.
use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableCommand {
    AddRowAfter,
    AddColumnAfter,
    DeleteRow,
    DeleteColumn,
    DeleteTable,
}
impl Model {
    fn empty_cell(&mut self, header: bool) -> Result<Arc<Node>, EditError> {
        let paragraph = Node::make(self.fresh(), "paragraph", json!({}), vec![])?;
        Node::make(
            self.fresh(),
            "table_cell",
            json!({"header":header}),
            vec![paragraph],
        )
    }
    fn empty_row(&mut self, columns: usize, header: bool) -> Result<Arc<Node>, EditError> {
        let mut cells = vec![];
        for _ in 0..columns {
            cells.push(self.empty_cell(header)?);
        }
        Node::make(self.fresh(), "table_row", json!({}), cells)
    }
    pub fn insert_table(
        &mut self,
        position: &Position,
        rows: usize,
        columns: usize,
    ) -> Result<Change, EditError> {
        if rows == 0 || columns == 0 {
            return Err(EditError::InvalidInput);
        }
        if rows > crate::limits::document_rows() || columns > crate::limits::document_columns() {
            return Err(EditError::Limit);
        }
        let path = self.inline_path(position)?;
        if path.is_empty()
            || (0..path.len())
                .any(|i| at(&self.root, &path[..i]).is_ok_and(|n| n.kind == "table_cell"))
        {
            return Err(EditError::UnsupportedContext);
        }
        let mut children = vec![];
        for row in 0..rows {
            children.push(self.empty_row(columns, row == 0)?);
        }
        let table = Node::make(self.fresh(), "table", json!({}), children)?;
        let caret = first(&table.children[usize::from(rows > 1)].children[0]);
        let parent_path = &path[..path.len() - 1];
        let parent = at(&self.root, parent_path)?;
        let mut siblings = parent.children.clone();
        let i = path[path.len() - 1];
        if siblings[i].children.is_empty() {
            siblings[i] = table;
        } else {
            siblings.insert(i + 1, table);
        }
        let replacement = Node::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            siblings,
        )?;
        let mut work = rows * (2 * columns + 1) + 2;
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
    pub fn table_command(
        &mut self,
        position: &Position,
        command: TableCommand,
    ) -> Result<Change, EditError> {
        let path = self
            .paths
            .get(&position.id)
            .ok_or(EditError::Selection)?
            .clone();
        let depth = (0..=path.len())
            .rev()
            .find(|i| at(&self.root, &path[..*i]).is_ok_and(|n| n.kind == "table"))
            .ok_or(EditError::UnsupportedContext)?;
        let table_path = &path[..depth];
        let table = at(&self.root, table_path)?.clone();
        let row = *path.get(depth).ok_or(EditError::Selection)?;
        let column = *path.get(depth + 1).ok_or(EditError::Selection)?;
        let width = table.children[0].children.len();
        let remove = command == TableCommand::DeleteTable
            || command == TableCommand::DeleteRow && table.children.len() == 1
            || command == TableCommand::DeleteColumn && width == 1;
        let replacement = if remove {
            Node::make(self.fresh(), "paragraph", json!({}), vec![])?
        } else {
            let mut rows = table.children.clone();
            match command {
                TableCommand::AddRowAfter => {
                    if rows.len() == crate::limits::document_rows() {
                        return Err(EditError::Limit);
                    }
                    rows.insert(row + 1, self.empty_row(width, false)?);
                }
                TableCommand::DeleteRow => {
                    rows.remove(row);
                }
                TableCommand::AddColumnAfter | TableCommand::DeleteColumn => {
                    if command == TableCommand::AddColumnAfter
                        && width == crate::limits::document_columns()
                    {
                        return Err(EditError::Limit);
                    }
                    for (index, r) in rows.iter_mut().enumerate() {
                        let mut cells = r.children.clone();
                        if command == TableCommand::AddColumnAfter {
                            cells.insert(column + 1, self.empty_cell(index == 0)?);
                        } else {
                            cells.remove(column);
                        }
                        *r = Node::make(r.id.clone(), "table_row", json!({}), cells)?;
                    }
                }
                TableCommand::DeleteTable => unreachable!(),
            }
            for (index, r) in rows.iter_mut().enumerate() {
                if r.children
                    .iter()
                    .any(|c| c.attrs["header"] != json!(index == 0))
                {
                    let cells = r
                        .children
                        .iter()
                        .map(|c| {
                            Node::make(
                                c.id.clone(),
                                "table_cell",
                                json!({"header":index==0}),
                                c.children.clone(),
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    *r = Node::make(r.id.clone(), "table_row", json!({}), cells)?;
                }
            }
            Node::make(table.id.clone(), "table", json!({}), rows)?
        };
        let caret = if remove {
            first(&replacement)
        } else {
            let r = row.min(replacement.children.len() - 1);
            let c = column.min(replacement.children[r].children.len() - 1);
            first(&replacement.children[r].children[c])
        };
        let mut work = replacement.stats.nodes;
        let root = replace(&self.root, table_path, replacement, &mut work)?;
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
}
fn first(node: &Node) -> Position {
    if let Some(child) = node.children.first() {
        first(child)
    } else {
        Position {
            id: node.id.clone(),
            offset: 0,
        }
    }
}

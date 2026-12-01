//! Strict HTML-style templates, not the browser's error-recovering HTML parser.
use crate::{Diagnostic, ast::*, parser};

pub fn parse(source: &str, line: usize, column: usize) -> Result<Vec<Node>, Diagnostic> {
    parse_at(source, line, column, 0)
}
pub(crate) fn parse_at(
    source: &str,
    line: usize,
    column: usize,
    offset: usize,
) -> Result<Vec<Node>, Diagnostic> {
    let mut p = Template {
        source,
        offset,
        at: 0,
        line,
        column,
        count: 0,
    };
    p.nodes(None, 0)
}
struct Template<'a> {
    source: &'a str,
    offset: usize,
    at: usize,
    line: usize,
    column: usize,
    count: usize,
}
impl Template<'_> {
    fn rest(&self) -> &str {
        &self.source[self.at..]
    }
    fn error(&self, text: &str) -> Diagnostic {
        Diagnostic::new("PARSE", text, self.line, self.column).at_span(
            self.span().through(
                self.offset + self.at + self.rest().chars().next().map_or(0, char::len_utf8),
            ),
        )
    }
    fn span(&self) -> Span {
        Span::parsed(
            self.line,
            self.column,
            self.offset + self.at,
            self.offset + self.at,
        )
    }
    fn advance(&mut self, bytes: usize) {
        for c in self.source[self.at..self.at + bytes].chars() {
            if c == '\n' {
                self.line += 1;
                self.column = 1;
            } else {
                self.column += 1;
            }
        }
        self.at += bytes;
    }
    fn eat(&mut self, text: &str) -> bool {
        if self.rest().starts_with(text) {
            self.advance(text.len());
            true
        } else {
            false
        }
    }
    fn expect(&mut self, text: &str) -> Result<(), Diagnostic> {
        if self.eat(text) {
            Ok(())
        } else {
            Err(self.error(&format!("expected {text}")))
        }
    }
    fn space(&mut self) {
        let bytes = self
            .rest()
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf8)
            .sum();
        self.advance(bytes);
    }
    fn name(&mut self) -> Result<String, Diagnostic> {
        let bytes = self
            .rest()
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
            .count();
        if bytes == 0 {
            return Err(self.error("expected element/attribute name"));
        }
        let name = self.rest()[..bytes].to_owned();
        self.advance(bytes);
        Ok(name)
    }
    fn expression_body(&mut self) -> Result<(String, usize, usize, usize), Diagnostic> {
        let (line, column) = (self.line, self.column);
        let offset = self.offset + self.at;
        let mut quote = false;
        let mut escape = false;
        let mut braces = 0;
        let mut end = None;
        for (i, c) in self.rest().char_indices() {
            if quote {
                if c == '"' && !escape {
                    quote = false;
                }
                escape = c == '\\' && !escape;
            } else if c == '"' {
                quote = true;
            } else if c == '{' {
                braces += 1;
            } else if c == '}' {
                if braces == 0 {
                    end = Some(i);
                    break;
                }
                braces -= 1;
            }
        }
        let end = end.ok_or_else(|| self.error("unterminated expression"))?;
        let text = self.rest()[..end].to_owned();
        self.advance(end + 1);
        Ok((text, line, column, offset))
    }
    fn interpolation(&mut self) -> Result<Expr, Diagnostic> {
        self.expect("{")?;
        let (text, line, column, offset) = self.expression_body()?;
        parser::expression(&text, line, column, offset)
    }
    fn nodes(&mut self, parent: Option<&str>, depth: usize) -> Result<Vec<Node>, Diagnostic> {
        if depth > crate::limits::template_depth() {
            return Err(self.error("view nesting exceeds prototype limit"));
        }
        let mut nodes = vec![];
        while !self.rest().is_empty() {
            if self.rest().starts_with("{:else}")
                || self.rest().starts_with("{/if}")
                || self.rest().starts_with("{/each}")
                || self.rest().starts_with("{/outlet}")
            {
                if parent.is_some_and(|p| p.starts_with('#')) {
                    return Ok(nodes);
                }
                return Err(self.error("unexpected view block terminator"));
            }
            if self.eat("</") {
                let name = self.name()?;
                self.space();
                self.expect(">")?;
                if parent != Some(name.as_str()) {
                    return Err(self.error("mismatched closing element"));
                }
                return Ok(nodes);
            }
            self.count += 1;
            if self.count > crate::limits::template_nodes() {
                return Err(self.error("too many template nodes"));
            }
            let node_span = self.span();
            let mut node = if self.eat("{#if ") {
                let (text, line, column, offset) = self.expression_body()?;
                let condition = parser::expression(&text, line, column, offset)?;
                let yes = self.nodes(Some("#if"), depth + 1)?;
                let no = if self.eat("{:else}") {
                    self.nodes(Some("#if"), depth + 1)?
                } else {
                    vec![]
                };
                self.expect("{/if}")?;
                Node::If {
                    span: Default::default(),
                    origins: vec![],
                    condition,
                    yes,
                    no,
                }
            } else if self.eat("{#outlet ") {
                let (text, line, column, offset) = self.expression_body()?;
                let (value, name, key) = parser::each_expression(&text, line, column, offset)?;
                let span = value.span;
                let children = self.nodes(Some("#outlet"), depth + 1)?;
                self.expect("{/outlet}")?;
                Node::Each {
                    span: Default::default(),
                    origins: vec![],
                    items: Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: ExprKind::List(vec![value]),
                        span,
                    },
                    name,
                    key,
                    children,
                }
            } else if self.eat("{#each ") {
                let (text, line, column, offset) = self.expression_body()?;
                let (items, name, key) = parser::each_expression(&text, line, column, offset)?;
                let children = self.nodes(Some("#each"), depth + 1)?;
                self.expect("{/each}")?;
                Node::Each {
                    span: Default::default(),
                    origins: vec![],
                    items,
                    name,
                    key,
                    children,
                }
            } else if self.eat("<") {
                let span = Span::parsed(
                    self.line,
                    self.column - 1,
                    self.offset + self.at - 1,
                    self.offset + self.at,
                );
                let tag = self.name()?;
                let mut attributes = vec![];
                loop {
                    let before = self.at;
                    self.space();
                    if self.eat(">") {
                        break;
                    }
                    if self.at == before {
                        return Err(
                            self.error("attributes require whitespace; void elements use >")
                        );
                    }
                    if attributes.len() >= crate::limits::element_attributes() {
                        return Err(self.error("too many attributes"));
                    }
                    let attribute_span = self.span();
                    let name = self.name()?;
                    let directive = if self.eat(":") {
                        Some(self.name()?)
                    } else {
                        None
                    };
                    self.space();
                    self.expect("=")?;
                    self.space();
                    let mut attribute = if name == "let"
                        && let Some(key) = &directive
                    {
                        if tag != "fill" {
                            return Err(self.error("let bindings belong to slot fills"));
                        }
                        self.expect("\"")?;
                        let end = self
                            .rest()
                            .find('"')
                            .ok_or_else(|| self.error("unterminated fill binding"))?;
                        let value = self.rest()[..end].to_string();
                        self.advance(end + 1);
                        Attribute::Static {
                            span: Default::default(),
                            name: format!("let:{key}"),
                            value,
                        }
                    } else if let Some(key) = directive {
                        let expr = if name == "event" {
                            self.expect("{")?;
                            let (body, line, column, offset) = self.expression_body()?;
                            parser::event_policy(&body, line, column, offset)?
                        } else if name == "drag" && self.eat("\"") {
                            let literal_span = self.span();
                            let end = self
                                .rest()
                                .find('"')
                                .ok_or_else(|| self.error("unterminated drag option"))?;
                            let text = self.rest()[..end].to_string();
                            self.advance(end + 1);
                            Expr {
                                type_arguments: vec![],
                                origins: vec![],
                                kind: ExprKind::Literal(Value::Text(text)),
                                span: literal_span.through(self.offset + self.at - 1),
                            }
                        } else {
                            self.interpolation()?
                        };
                        match name.as_str() {
                            "drag" | "route" | "external" | "event" | "ref" | "activate"
                            | "style" => Attribute::Dynamic {
                                span: Default::default(),
                                name: format!("{name}:{key}"),
                                value: expr,
                            },
                            "bind" => Attribute::Bind {
                                span: Default::default(),
                                property: key,
                                state: binding_path(&expr)
                                    .ok_or_else(|| {
                                        self.error("binding requires a local state field path")
                                    })?
                                    .join("."),
                            },
                            "on" => {
                                if !expr.type_arguments.is_empty() {
                                    return Err(
                                        self.error("action handlers do not take type arguments")
                                    );
                                }
                                let (action,arguments)=match expr.kind {ExprKind::Name(n)=>(n,vec![]),ExprKind::Call(n,args)=>(n,args),_=>return Err(self.error("event handler requires an action name or action(arguments)"))};
                                Attribute::Event {
                                    span: Default::default(),
                                    event: key,
                                    action,
                                    arguments,
                                }
                            }
                            _ => return Err(self.error("unknown binding directive")),
                        }
                    } else if name == "types" && self.rest().starts_with('{') {
                        self.expect("{")?;
                        let (body, line, column, offset) = self.expression_body()?;
                        Attribute::Types {
                            span: Default::default(),
                            arguments: parser::template_types(&body, line, column, offset)?,
                        }
                    } else if self.rest().starts_with('{') {
                        Attribute::Dynamic {
                            span: Default::default(),
                            name,
                            value: self.interpolation()?,
                        }
                    } else {
                        self.expect("\"")?;
                        let end = self
                            .rest()
                            .find('"')
                            .ok_or_else(|| self.error("unterminated attribute"))?;
                        let value = entities(&self.rest()[..end]).map_err(|s| self.error(s))?;
                        self.advance(end + 1);
                        Attribute::Static {
                            span: Default::default(),
                            name,
                            value,
                        }
                    };
                    *attribute.span_mut() = attribute_span.through(self.offset + self.at);
                    attributes.push(attribute);
                }
                let children = if matches!(tag.as_str(), "input" | "br" | "hr" | "img") {
                    vec![]
                } else {
                    self.nodes(Some(&tag), depth + 1)?
                };
                Node::Element {
                    origins: vec![],
                    span: span.through(self.offset + self.at),
                    tag,
                    attributes,
                    children,
                }
            } else if self.rest().starts_with('{') {
                Node::Text {
                    value: self.interpolation()?,
                }
            } else {
                let end = self.rest().find(['<', '{']).unwrap_or(self.rest().len());
                let raw = &self.rest()[..end];
                let text = entities(raw).map_err(|s| self.error(s))?;
                let indentation = raw.trim().is_empty() && raw.contains('\n');
                let span = self.span().through(self.offset + self.at + end);
                self.advance(end);
                if indentation {
                    continue;
                }
                Node::Text {
                    value: Expr {
                        type_arguments: vec![],
                        origins: vec![],
                        kind: ExprKind::Literal(Value::Text(text)),
                        span,
                    },
                }
            };
            if !matches!(node, Node::Text { .. }) {
                *node.span_mut() = node_span.through(self.offset + self.at);
            }
            nodes.push(node);
        }
        if parent.is_some() {
            Err(self.error("missing closing element"))
        } else {
            Ok(nodes)
        }
    }
}

fn entities(source: &str) -> Result<String, &'static str> {
    let mut out = String::new();
    let mut rest = source;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let end = rest
            .find(';')
            .ok_or("entity requires a semicolon (use &amp; for &)")?;
        let name = &rest[..end];
        let c = match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            _ => {
                let n = if let Some(hex) = name.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    name.strip_prefix('#').and_then(|n| n.parse::<u32>().ok())
                };
                n.and_then(char::from_u32)
                    .filter(|c| !c.is_control())
                    .ok_or("unsupported HTML entity")?
            }
        };
        out.push(c);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn binding_path(expr: &Expr) -> Option<Vec<String>> {
    match &expr.kind {
        ExprKind::Name(n) => Some(vec![n.clone()]),
        ExprKind::Field(base, f) => {
            let mut path = binding_path(base)?;
            path.push(f.clone());
            Some(path)
        }
        _ => None,
    }
}
pub(crate) fn static_attr<'a>(attrs: &'a [Attribute], key: &str) -> Option<&'a str> {
    attrs.iter().find_map(|a| match a {
        Attribute::Static { name, value, .. } if name == key => Some(value.as_str()),
        _ => None,
    })
}

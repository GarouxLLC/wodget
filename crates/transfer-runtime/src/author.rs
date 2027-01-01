//! Executable subset of resolved transfer IR. Only instructions are encoded.
//! A live value, suspended environment or file has no wire implementation.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap as Map;

#[derive(Serialize, Deserialize)]
pub(crate) struct Program {
    pub schema: u32,
    pub transport: Option<transport::Plan>,
    pub save: Option<SaveButton>,
    pub picker_ui: picker::Config,
    pub source: Digest,
    pub initial: Map<String, Expr>,
    pub actions: Map<String, Vec<Op>>,
    pub clicks: Map<String, Option<Expr>>,
    pub picker: String,
    pub multiple: bool,
    pub handler: String,
    pub parameter: String,
    pub disabled: Option<Expr>,
    pub text: Vec<Expr>,
    pub status: Option<Expr>,
    pub release: Option<String>,
    pub read: Option<String>,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct SaveButton {
    pub label: String,
    pub operation: String,
    pub argument: Expr,
    pub disabled: Option<Expr>,
    pub handler: String,
    pub parameter: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Arm<T>(pub String, pub Option<String>, pub T);
#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum Expr {
    Null,
    Text(String),
    Bool(bool),
    Num(f64),
    List(Vec<Expr>),
    Record(Map<String, Expr>),
    State(String),
    Local(String),
    Pending(String),
    Field(Box<Expr>, String),
    Compare(Box<Expr>, Box<Expr>, bool),
    Filter(Box<Expr>, String, Box<Expr>),
    Find(Box<Expr>, String, Box<Expr>),
    Has(Box<Expr>),
    Not(Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Match(Box<Expr>, Vec<Arm<Expr>>),
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum Op {
    Set(String, Expr),
    Match(Expr, Vec<Arm<Vec<Op>>>),
    Await(String, String, Expr),
}
#[derive(Clone)]
pub(crate) enum Value {
    Null,
    Text(String),
    Bool(bool),
    Num(f64),
    File(File),
    Record(State),
    List(Vec<Value>),
    Tagged(&'static str, Box<Value>),
}
pub(crate) type State = Map<String, Value>;
type ScopeStack = Vec<(Vec<Op>, State)>;
pub(crate) struct Suspension {
    pub action: String,
    pub operation: String,
    pub file: File,
    pub arguments: Vec<u8>,
    pub removal: Option<File>,
    name: String,
    stack: ScopeStack,
}
impl Suspension {
    pub fn invocation(&self) -> Invocation<'_> {
        Invocation {
            operation: &self.operation,
            file: Some(self.file),
            context: digest(&self.arguments),
            argument_bytes: self.arguments.len() as u32,
        }
    }
}
impl Value {
    fn boolean(self) -> Result<bool> {
        if let Self::Bool(b) = self {
            Ok(b)
        } else {
            Err(Error::Render)
        }
    }
    fn bind<'a, T>(self, arms: &'a [Arm<T>], locals: &State) -> Result<(&'a T, State)> {
        let (tag, payload) = match self {
            Self::Tagged(tag, v) => (tag, *v),
            Self::Null => ("None", Self::Null),
            v => ("Some", v),
        };
        let Arm(_, binding, body) = arms.iter().find(|a| a.0 == tag).ok_or(Error::Render)?;
        let mut env = locals.clone();
        if let Some(name) = binding {
            env.insert(name.clone(), payload);
        }
        Ok((body, env))
    }
    pub fn problem(reason: Refusal) -> Self {
        let (code, retry) = match reason {
            Refusal::Denied => ("denied", "never"),
            Refusal::Budget | Refusal::Exhausted => ("budget", "never"),
            Refusal::Protocol => ("protocol", "never"),
            Refusal::Busy | Refusal::Unavailable | Refusal::Drain => ("unavailable", "safe"),
        };
        Self::Record(State::from([
            ("code".into(), Self::Text(code.into())),
            ("retry".into(), Self::Text(retry.into())),
        ]))
    }
    fn row(row: &Row) -> Self {
        let mut r = State::from([(row.file_field.clone(), Self::File(row.file))]);
        for (name, v) in [
            ("name", &row.name),
            ("media_type", &row.media_type),
            ("selection_id", &row.selection_id),
        ] {
            if let Some(s) = v {
                r.insert(name.into(), Self::Text(s.clone()));
            }
        }
        if let Some(size) = row.size {
            r.insert("size".into(), Self::Num(size.into()));
        }
        Self::Record(r)
    }
    pub fn holds(&self, file: File) -> bool {
        match self {
            Self::File(f) => file == *f,
            Self::Record(r) => r.values().any(|v| v.holds(file)),
            Self::List(l) => l.iter().any(|v| v.holds(file)),
            Self::Tagged(_, payload) => payload.holds(file),
            _ => false,
        }
    }
    fn split(self) -> Result<(File, Vec<u8>)> {
        match self {
            Self::File(f) => Ok((f, vec![])),
            Self::Record(fields) => {
                let mut file = None;
                let mut args = Map::new();
                for (k, v) in fields {
                    let p = match v {
                        Self::File(f) if file.is_none() => {
                            file = Some(f);
                            continue;
                        }
                        Self::Text(s) => serde_json::json!(s),
                        Self::Num(n) => serde_json::json!(n),
                        Self::Bool(b) => serde_json::json!(b),
                        _ => return Err(Error::Render),
                    };
                    args.insert(k, p);
                }
                let bytes = serde_json::to_vec(&args).map_err(|_| Error::Render)?;
                Ok((file.ok_or(Error::Render)?, bytes))
            }
            _ => Err(Error::Render),
        }
    }
}
// During synchronous picker delivery, an independently parked action can
// still be pending. Never infer its status from the handler's name.
#[derive(Clone, Copy, Default)]
struct Active<'a> {
    current: Option<&'a str>,
    parked: Option<&'a str>,
}
impl Expr {
    fn eval(&self, state: &State, locals: &State, pending: Active<'_>) -> Result<Value> {
        let eval = |x: &Self| x.eval(state, locals, pending);
        Ok(match self {
            Self::Null => Value::Null,
            Self::Text(s) => Value::Text(s.clone()),
            Self::Bool(b) => Value::Bool(*b),
            Self::Num(n) => Value::Num(*n),
            Self::State(k) => state.get(k).cloned().ok_or(Error::Render)?,
            Self::Local(k) => locals.get(k).cloned().ok_or(Error::Render)?,
            Self::Pending(k) => Value::Bool(
                Some(k.as_str()) == pending.current || Some(k.as_str()) == pending.parked,
            ),
            Self::If(x, y, z) => eval(if eval(x)?.boolean()? { y } else { z })?,
            Self::List(l) => Value::List(l.iter().map(eval).collect::<Result<_>>()?),
            Self::Record(r) => Value::Record(
                r.iter()
                    .map(|(k, v)| Ok((k.clone(), eval(v)?)))
                    .collect::<Result<_>>()?,
            ),
            Self::Has(x) => Value::Bool(!matches!(eval(x)?, Value::Null)),
            Self::Not(x) => Value::Bool(!eval(x)?.boolean()?),
            Self::Or(x, y) => Value::Bool(eval(x)?.boolean()? || eval(y)?.boolean()?),
            Self::Field(x, k) => {
                let Value::Record(mut r) = eval(x)? else {
                    return Err(Error::Render);
                };
                r.remove(k).ok_or(Error::Render)?
            }
            Self::Compare(x, y, equal) => {
                let (Value::Text(a), Value::Text(b)) = (eval(x)?, eval(y)?) else {
                    return Err(Error::Render);
                };
                Value::Bool((a == b) == *equal)
            }
            Self::Find(x, key, cond) | Self::Filter(x, key, cond) => {
                let filter = matches!(self, Self::Filter(..));
                let mut kept = Vec::new();
                let Value::List(items) = eval(x)? else {
                    return Err(Error::Render);
                };
                let mut env = locals.clone();
                for v in items {
                    env.insert(key.clone(), v.clone());
                    if cond.eval(state, &env, pending)?.boolean()? {
                        if !filter {
                            return Ok(v);
                        }
                        kept.push(v);
                    }
                }
                if filter {
                    Value::List(kept)
                } else {
                    Value::Null
                }
            }
            Self::Match(x, arms) => {
                let (expr, env) = eval(x)?.bind(arms, locals)?;
                expr.eval(state, &env, pending)?
            }
        })
    }
}
impl Program {
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn export(&self, state: &State) -> Result<(String, String)> {
        let button = self.save.as_ref().ok_or(Error::Stale)?;
        self.enabled(&button.disabled, state, None)?;
        let Value::Record(mut fields) =
            button
                .argument
                .eval(state, &State::new(), Active::default())?
        else {
            return Err(Error::Render);
        };
        match (fields.remove("name"), fields.remove("content")) {
            (Some(Value::Text(name)), Some(Value::Text(content))) if fields.is_empty() => {
                Ok((name, content))
            }
            _ => Err(Error::Render),
        }
    }
    pub fn init(&self) -> Result<State> {
        self.initial
            .iter()
            .map(|(k, v)| {
                Ok((
                    k.clone(),
                    v.eval(&State::new(), &State::new(), Active::default())?,
                ))
            })
            .collect()
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn announcement(&self, s: &State, pending: Option<&str>) -> Option<String> {
        match self
            .status
            .as_ref()?
            .eval(
                s,
                &State::new(),
                Active {
                    current: pending,
                    parked: None,
                },
            )
            .ok()?
        {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }
    pub fn project(&self, s: &State, pending: Option<&str>) -> Result<String> {
        let mut text = String::new();
        for (index, e) in self.text.iter().enumerate() {
            let Value::Text(v) = e.eval(
                s,
                &State::new(),
                Active {
                    current: pending,
                    parked: None,
                },
            )?
            else {
                return Err(Error::Render);
            };
            if index != 0 {
                text.push('\n');
            }
            if text.len().saturating_add(v.len()) > 262144 {
                return Err(Error::Render);
            }
            text.push_str(&v);
        }
        Ok(text)
    }
    pub fn enabled(&self, guard: &Option<Expr>, s: &State, pending: Option<&str>) -> Result<()> {
        self.enabled_with_locals(guard, s, &State::new(), pending)
    }
    pub fn enabled_with_locals(
        &self,
        guard: &Option<Expr>,
        s: &State,
        locals: &State,
        pending: Option<&str>,
    ) -> Result<()> {
        if let Some(x) = guard
            && x.eval(
                s,
                locals,
                Active {
                    current: pending,
                    parked: None,
                },
            )?
            .boolean()?
        {
            return Err(Error::Busy);
        }
        Ok(())
    }
    pub fn select(&self, s: &mut State, selection: &Selection, parked: Option<&str>) -> Result<()> {
        let (tag, v) = match selection {
            Selection::Candidate(rows) if self.multiple => (
                "Returned",
                Value::List(rows.iter().map(Value::row).collect()),
            ),
            Selection::Candidate(rows) => {
                ("Returned", Value::row(rows.first().ok_or(Error::Render)?))
            }
            Selection::Failed(reason) => ("Failed", Value::problem(*reason)),
            Selection::Cancelled => ("Cancelled", Value::Null),
        };
        let env = State::from([(self.parameter.clone(), Value::Tagged(tag, Box::new(v)))]);
        if self.start(s, &self.handler, env, parked)?.is_some() {
            return Err(Error::Render);
        }
        Ok(())
    }
    pub fn start(
        &self,
        s: &mut State,
        action: &str,
        locals: State,
        parked: Option<&str>,
    ) -> Result<Option<Suspension>> {
        let mut ops = self.actions.get(action).ok_or(Error::Stale)?.clone();
        ops.reverse();
        run(s, action, vec![(ops, locals)], parked)
    }
    pub fn resume(
        &self,
        s: &mut State,
        mut saved: Suspension,
        out: Outcome,
        response: Option<Value>,
    ) -> Result<Option<Suspension>> {
        let (tag, value) = match out {
            Outcome::Returned if self.release.as_ref() == Some(&saved.operation) => {
                ("Returned", Value::Record(State::new()))
            }
            Outcome::Returned => ("Returned", response.ok_or(Error::Render)?),
            Outcome::Cancelled => ("Cancelled", Value::Null),
            Outcome::Failed(reason) => ("Failed", Value::problem(reason)),
            Outcome::Unknown(id) => (
                "Unknown",
                Value::Record(State::from([("id".into(), Value::Text(id.public_id()))])),
            ),
        };
        let env = &mut saved.stack.last_mut().ok_or(Error::Render)?.1;
        env.insert(saved.name, Value::Tagged(tag, Box::new(value)));
        // A keyed click consumes its single release when the first segment
        // commits. Never allow the continuation to stage another invocation.
        if let Some(file) = saved.removal
            && (saved.file != file || self.release.as_ref() != Some(&saved.operation))
        {
            return Err(Error::Stale);
        }
        let next = run(s, &saved.action, saved.stack, None)?;
        if saved.removal.is_some() && next.is_some() {
            return Err(Error::Stale);
        }
        Ok(next)
    }
}
fn run(
    s: &mut State,
    action: &str,
    mut stack: ScopeStack,
    parked: Option<&str>,
) -> Result<Option<Suspension>> {
    let active = Active {
        current: Some(action),
        parked,
    };
    while let Some((ops, env)) = stack.last_mut() {
        let Some(op) = ops.pop() else {
            stack.pop();
            continue;
        };
        match op {
            Op::Set(k, x) => {
                let v = x.eval(s, env, active)?;
                *s.get_mut(&k).ok_or(Error::Render)? = v;
            }
            Op::Match(x, arms) => {
                let (body, locals) = x.eval(s, env, active)?.bind(&arms, env)?;
                stack.push((body.iter().rev().cloned().collect(), locals));
            }
            Op::Await(operation, name, x) => {
                let (file, arguments) = x.eval(s, env, active)?.split()?;
                return Ok(Some(Suspension {
                    action: action.into(),
                    operation,
                    file,
                    arguments,
                    removal: None,
                    name,
                    stack,
                }));
            }
        }
    }
    Ok(None)
}
